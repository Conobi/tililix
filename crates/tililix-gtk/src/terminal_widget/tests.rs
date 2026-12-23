//! Terminal widget tests; display-gated ones run only through scripts/gtk-test.sh.

use super::*;
use gtk4::prelude::{AdjustmentExt, GtkWindowExt};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tililix_core::bench::LockSite;

mod animation;
mod clipboard;
mod input;
mod maintain;
mod scrollbar_estimates;
mod search;
mod selection_big;

/// A widget running `cat`, which prints nothing that could disturb the
/// selection under test.
fn quiet_widget() -> TerminalWidget {
    let launch = tililix_pty::Launch::command(&["cat".into()], std::path::Path::new("/"))
        .expect("cat is on PATH");
    set_pending_launch(launch, None);
    TerminalWidget::new()
}

/// What the pane's terminal answers to `query`, concatenated.
fn reply_to(widget: &TerminalWidget, query: &[u8]) -> Vec<u8> {
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| {
            t.feed(query);
            let mut replies = tililix_term::term::Replies::default();
            t.take_replies(&mut replies);
            replies.iter().flatten().copied().collect()
        })
        .expect("the pane has a terminal")
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_new_pane_answers"]
fn a_new_pane_answers_the_product_device_attributes() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    assert_eq!(reply_to(&widget, b"\x1b[>c"), b"\x1b[>1;1;0c");
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh the_spawned_term_name"]
fn the_spawned_term_name_reaches_xtgettcap() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let name = tililix_pty::terminfo::choose_term();
    let hex: String = name.bytes().map(|b| format!("{b:02X}")).collect();
    let expected = format!("\x1bP1+r544E={hex}\x1b\\");
    // `TN` is hex 544e.
    assert_eq!(reply_to(&widget, b"\x1bP+q544e\x1b\\"), expected.as_bytes());
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_focus_change_writes"]
fn a_focus_change_writes_the_focus_report() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let writes = widget.capture_pty_writes();
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"\x1b[?1004h"));
    widget.imp().report_focus(false);
    widget.imp().report_focus(true);
    let mut sent = Vec::new();
    pump_until(Duration::from_secs(2), || {
        while let Ok(bytes) = writes.try_recv() {
            sent.extend(bytes);
        }
        sent.len() >= 6
    });
    assert_eq!(sent, b"\x1b[O\x1b[I");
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
    widget.imp().refresh_snapshot_blocking();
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
    widget.imp().refresh_snapshot_blocking();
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
        .with_terminal(LockSite::Other, |t| usize::from(t.engine().size().cols))
        .expect("terminal")
        - 1;
    widget.imp().refresh_snapshot_blocking();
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
    widget.imp().refresh_snapshot_blocking();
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
    widget.imp().refresh_snapshot_blocking();
    widget.imp().begin_selection((3, 3), 2, false);
    widget.imp().begin_selection((4, 0), 3, true);
    assert!(widget.try_perform_action("terminal.copy"));
    widget.imp().on_typing();
    widget.apply_cursor_config(tililix_core::CursorStyle::Bar, false);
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

/// A press reads the live viewport, not the drawn frame's: the snapshot here is a scroll behind.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_press_reads_the_live_viewport"]
fn a_press_reads_the_live_viewport() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let lines: String = (0..40).map(|i| format!("w{i:02}\r\n")).collect();
    let rows = widget
        .imp()
        .with_terminal(LockSite::Other, |t| {
            t.feed(lines.as_bytes());
            usize::from(t.engine().size().rows)
        })
        .expect("terminal");
    assert!(rows <= 38, "premise: viewport row 7 shows a numbered line");
    widget.imp().refresh_snapshot_blocking();
    widget.imp().scroll_for_test(-10);
    widget.imp().begin_selection((7, 1), 2, false);
    assert_eq!(
        widget.imp().selection_text(),
        Some(format!("w{:02}", 38 - rows))
    );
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
    widget.type_keys(b"x");
    assert_eq!(
        *recorder.0.lock().expect("recorder"),
        [(std::thread::current().id(), b"x".to_vec())]
    );
    assert!(
        widget.imp().typed_key_for_test().is_some(),
        "a key press records its instant"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh the_wheel_on_the_alternate_screen_writes_cursor_keys"]
fn the_wheel_on_the_alternate_screen_writes_cursor_keys() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"\x1b[?1049h"));
    widget.imp().set_selection((0, 0), (0, 4));
    let recorder = Arc::new(ThreadRecorder(Mutex::new(Vec::new())));
    widget.pty_writer().set_observer(Some(recorder.clone()));
    let stop = widget
        .imp()
        .on_wheel(1.0, (2.0, 2.0), gdk4::ModifierType::empty());
    assert_eq!(stop, glib::Propagation::Stop);
    let written: Vec<u8> = recorder
        .0
        .lock()
        .expect("recorder")
        .iter()
        .flat_map(|(_, bytes)| bytes.clone())
        .collect();
    assert_eq!(written, b"\x1b[B\x1b[B\x1b[B");
    assert!(
        !widget.imp().has_selection(),
        "the wheel's cursor keys kept the selection"
    );
}

/// The wake callback takes no terminal lock: under a flood each acquisition
/// waits behind a parse slice while the parse thread re-posts wakes that
/// starve GTK's paint.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh the_wake_takes_no_terminal_lock"]
fn the_wake_takes_no_terminal_lock() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let took = widget.wake_while_terminal_locked(Duration::from_millis(1500));
    assert!(
        took < Duration::from_millis(500),
        "the wake waited {took:?} for the terminal"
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
    widget.send_bytes(&paste);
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
    widget.send_bytes(b"\x03");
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

/// A shell that sends no title (Fedora's login shell) is titled after its directory, then
/// after the program it runs (even a silent one, within the interaction delay), following `cd`; `current_title` stays empty.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_silent_shells_title_follows_cd_and_its_program"]
fn a_silent_shells_title_follows_cd_and_its_program() {
    crate::test_display::init_test_display();
    let argv: Vec<std::ffi::OsString> = ["env", "PS1=$ ", "bash", "--norc", "--noprofile"]
        .map(Into::into)
        .into();
    let launch = tililix_pty::Launch::command(&argv, std::path::Path::new("/"))
        .expect("env and bash are on PATH");
    set_pending_launch(launch, None);
    let pane = TerminalWidget::new();
    // A command launch is titled by its argv[0]; a login shell, which this stands in for, is not.
    pane.imp().current_title.borrow_mut().clear();
    let window = gtk4::Window::new();
    window.set_default_size(600, 400);
    window.set_child(Some(&pane));
    window.present();
    wait_for("the first prompt's directory", || {
        pane.display_title() == "/"
    });

    pane.type_keys(b"cd /tmp\n");
    wait_for("the title to follow cd", || pane.display_title() == "/tmp");

    // Let the refresh the output armed fire, so the one below is armed by the typing alone.
    pump_for(Duration::from_millis(1500));
    pane.type_keys(b"sleep 4\n");
    // `sleep` prints nothing once started: only the interaction timer (1 s) can name it.
    let named = pump_until(Duration::from_millis(2500), || {
        pane.display_title() == "sleep"
    });
    assert!(named, "sleep, got {:?}", pane.display_title());

    let back = pump_until(WAIT, || pane.display_title() == "/tmp");
    assert!(
        back,
        "directory after the program ends, got {:?}",
        pane.display_title()
    );
    assert_eq!(pane.current_title(), "", "nothing was sent by a program");
}

/// Safety-net deadline of a condition wait; only a failing test ever reaches it.
const WAIT: Duration = Duration::from_secs(10);

/// Runs the main loop until `done` holds; panics with `what` after [`WAIT`].
fn wait_for(what: &str, done: impl FnMut() -> bool) {
    assert!(pump_until(WAIT, done), "{what}");
}

/// Dispatches what is pending on the main context, at most 1000 sources, and returns.
fn drain_idle() {
    let ctx = glib::MainContext::default();
    for _ in 0..1000 {
        if !ctx.iteration(false) {
            break;
        }
    }
}

/// `cat` with the terminal's echo off: prints nothing by itself, unlike the user's shell.
fn quiet_launch() -> tililix_pty::Launch {
    let argv = ["sh", "-c", "stty -echo; exec cat"].map(std::ffi::OsString::from);
    tililix_pty::Launch::command(&argv, std::path::Path::new("/")).expect("sh is on PATH")
}

/// Waits for `n` frame-clock ticks of `widget`'s window: a frame count, not a duration.
fn wait_frames(widget: &impl glib::prelude::IsA<gtk4::Widget>, n: u32) {
    use gtk4::prelude::*;
    let root = widget.root().expect("a window").upcast::<gtk4::Widget>();
    let seen = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let counter = std::rc::Rc::clone(&seen);
    let id = root.add_tick_callback(move |_, _| {
        counter.set(counter.get() + 1);
        glib::ControlFlow::Continue
    });
    let done = pump_until(WAIT, || seen.get() >= n);
    id.remove();
    assert!(done, "only {} of {n} frame-clock ticks", seen.get());
}

/// Queues a draw of `term` and waits until it ran, so its snapshot holds what was fed before.
fn await_frame(term: &TerminalWidget) {
    let before = term.imp().refresh_count();
    term.imp().queue_draw_for_test();
    wait_for("no frame was drawn", || term.imp().refresh_count() > before);
}

/// Waits for the pane's derived title (it arrives a second after the shell starts) and for
/// the shader burst its new tab name wakes, so a measurement starts on a quiet pane.
fn await_title_settled(term: &TerminalWidget) {
    wait_for("no derived title", || !term.display_title().is_empty());
    wait_for("the title burst never ended", || {
        !term.imp().burst_running()
    });
}

/// The terminal of `tid`'s focused pane, once its widget exists.
fn tab_terminal(
    app: &crate::application::Application,
    tid: tililix_core::TabId,
) -> Option<TerminalWidget> {
    let pane = app.workspace().borrow().tab(tid)?.layout.focused();
    app.tab_widget(tid)?.terminal_for(pane)
}

/// Waits for a pane of `tid` outside `known` to draw its first frame; returns it.
fn await_new_pane(
    app: &crate::application::Application,
    tid: tililix_core::TabId,
    known: &[tililix_core::PaneId],
) -> tililix_core::PaneId {
    let fresh = || {
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.tab(tid)
            .expect("tab")
            .layout
            .leaves()
            .into_iter()
            .find(|p| !known.contains(p))
    };
    wait_for("the new pane never drew its first frame", || {
        fresh()
            .and_then(|p| app.tab_widget(tid)?.terminal_for(p))
            .is_some_and(|t| t.imp().frame.first_params.borrow().is_some())
    });
    fresh().expect("a new pane")
}

/// Waits for `moved`, torn off `old_tid`, to show in its new window; returns its new tab.
fn await_moved_pane(
    app: &crate::application::Application,
    moved: tililix_core::PaneId,
    old_tid: tililix_core::TabId,
) -> tililix_core::TabId {
    use gtk4::prelude::*;
    let settled = || {
        let (new_wid, new_tid) = app.workspace().borrow().locate_pane(moved)?;
        let window = app.window_widget(new_wid)?;
        let term = app.tab_widget(new_tid)?.terminal_for(moved)?;
        let wired = term.imp().wired_toplevel() == Some(window.upcast::<gtk4::Window>());
        (new_tid != old_tid && wired && term.imp().is_visible()).then_some(new_tid)
    };
    wait_for("the torn-off pane never settled in its window", || {
        settled().is_some()
    });
    settled().expect("settled")
}

/// Whether the first window's first tab has a focused pane that drew its first frame.
fn first_pane_drawn(app: &crate::application::Application) -> bool {
    let tid = app
        .workspace()
        .borrow()
        .windows()
        .first()
        .map(|w| w.tabs[0]);
    tid.and_then(|tid| tab_terminal(app, tid))
        .is_some_and(|t| t.imp().frame.first_params.borrow().is_some())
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
    // A time wait: it asserts that no second event follows `shell-exited`.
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
    wait_for("the child never flooded", || {
        let (total, _, len) = widget.imp().viewport_for_test();
        total > len
    });
    // The last reference: dropping it runs dispose (`run_dispose` is unsafe).
    assert_eq!(widget.ref_count(), 1, "something else holds the widget");
    let start = Instant::now();
    drop(widget);
    let took = start.elapsed();
    // Wakes posted before the dispose run now; none may emit.
    drain_idle();
    assert!(took < Duration::from_millis(300), "dispose took {took:?}");
    assert_eq!(exits.get(), 0, "a disposed pane emitted shell-exited");
}

/// Visibility, blink and synchronized-output display tests. Run each via
/// `scripts/gtk-test.sh <name>`.
mod visibility_tests {
    use super::*;
    use crate::application::Application;
    use gtk4::prelude::*;
    use tililix_core::{PaneId, SplitDirection, TabId, WindowId};

    /// One window, one tab, one pane. The pane runs `cat` with the terminal's echo off, not
    /// the user's shell: a shell's start-up output (a prompt that clears its line, a banner)
    /// lands whenever the shell gets there, and on a loaded machine that is after a test's own
    /// output, which it then overwrites.
    pub(super) fn seeded_app() -> (Application, WindowId, TabId) {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let app = Application::default();
        let argv = ["sh", "-c", "stty -echo; exec cat"].map(std::ffi::OsString::from);
        let launch =
            tililix_pty::Launch::command(&argv, std::path::Path::new("/")).expect("sh is on PATH");
        crate::cli_ops::open_window(
            &app,
            Some(crate::cli_ops::NewPane {
                profile: None,
                title: None,
                launch: launch.into(),
            }),
        );
        wait_for("the first pane never drew", || first_pane_drawn(&app));
        let (wid, tid) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            (ws.windows()[0].id, ws.windows()[0].tabs[0])
        };
        // A click on an unfocused pane only focuses it, so tests need the keys settled first.
        wait_for("the first pane never got the keys", || {
            tab_terminal(&app, tid).is_some_and(|t| t.has_focus())
        });
        (app, wid, tid)
    }

    /// [`seeded_app`] whose panes also run a search maintainer.
    pub(super) fn seeded_search_app() -> (Application, WindowId, TabId) {
        TerminalWidget::start_maintainers_for_test();
        seeded_app()
    }

    pub(super) fn focused_pane(app: &Application, tid: TabId) -> PaneId {
        app.workspace()
            .borrow()
            .tab(tid)
            .expect("tab")
            .layout
            .focused()
    }

    pub(super) fn terminal(app: &Application, tid: TabId, pane: PaneId) -> TerminalWidget {
        app.tab_widget(tid)
            .expect("tab widget")
            .terminal_for(pane)
            .expect("terminal")
    }

    /// Adds a second tab, brings `first` back to the front; returns the new tab.
    pub(super) fn background_tab(app: &Application, wid: WindowId, first: TabId) -> TabId {
        let created = app
            .workspace()
            .borrow_mut()
            .new_tab_in_window(wid, 1, None)
            .expect("a second tab");
        let bg = created.created_tabs[0];
        // `cat`, not the user's shell: its start-up output would land over what a test feeds.
        let pane = app
            .workspace()
            .borrow()
            .tab(bg)
            .expect("the new tab")
            .layout
            .focused();
        app.stash_launch(pane, quiet_launch().into());
        crate::reconcile::apply(app, &created);
        wait_for("the second tab never appeared", || {
            tab_terminal(app, bg).is_some()
        });
        activate(app, wid, first);
        bg
    }

    pub(super) fn activate(app: &Application, wid: WindowId, tid: TabId) {
        let target = tab_terminal(app, tid);
        let was_visible = target.as_ref().is_some_and(|t| t.imp().is_visible());
        let refreshes = target.as_ref().map_or(0, |t| t.imp().refresh_count());
        let summary = app
            .workspace()
            .borrow_mut()
            .activate_tab(wid, tid)
            .expect("activate");
        crate::reconcile::apply(app, &summary);
        let others: Vec<TabId> = app
            .workspace()
            .borrow()
            .windows()
            .iter()
            .find(|w| w.id == wid)
            .map(|w| w.tabs.iter().copied().filter(|t| *t != tid).collect())
            .unwrap_or_default();
        wait_for("the tab never became the only visible one", || {
            tab_terminal(app, tid).is_some_and(|t| {
                t.imp().is_visible() && (was_visible || t.imp().refresh_count() > refreshes)
            }) && others
                .iter()
                .all(|o| tab_terminal(app, *o).is_none_or(|t| !t.imp().is_visible()))
        });
    }

    /// Splits `pane`; returns the new pane.
    pub(super) fn split(app: &Application, tid: TabId, pane: PaneId) -> PaneId {
        let before = app
            .workspace()
            .borrow()
            .tab(tid)
            .expect("tab")
            .layout
            .leaves();
        let grid_before = terminal(app, tid, pane).imp().frame.grid.get();
        let summary = app
            .workspace()
            .borrow_mut()
            .split_pane(tid, pane, SplitDirection::Horizontal, None, false)
            .expect("a split");
        crate::reconcile::apply(app, &summary);
        let new_pane = await_new_pane(app, tid, &before);
        wait_for("the split never resized the pane", || {
            terminal(app, tid, pane).imp().frame.grid.get() != grid_before
        });
        new_pane
    }

    /// Whether any snapshot row contains `needle`.
    pub(super) fn shows(term: &TerminalWidget, needle: &str) -> bool {
        term.imp()
            .snapshot_text()
            .iter()
            .any(|l| l.contains(needle))
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh only_the_front_tab_is_visible"]
    fn only_the_front_tab_is_visible() {
        let (app, wid, first) = seeded_app();
        let bg = background_tab(&app, wid, first);
        let front = terminal(&app, first, focused_pane(&app, first));
        let back = terminal(&app, bg, focused_pane(&app, bg));
        assert!(front.imp().is_visible());
        assert!(!back.imp().is_visible(), "a non-selected tab is unmapped");
        activate(&app, wid, bg);
        assert!(back.imp().is_visible());
        assert!(!front.imp().is_visible());
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_maximized_pane_hides_its_sibling"]
    fn a_maximized_pane_hides_its_sibling() {
        let (app, _wid, tid) = seeded_app();
        let first = focused_pane(&app, tid);
        let second = split(&app, tid, first);
        let summary = app
            .workspace()
            .borrow_mut()
            .toggle_maximize(tid, first)
            .expect("maximize");
        crate::reconcile::apply(&app, &summary);
        wait_for("the zoom never hid the sibling", || {
            terminal(&app, tid, first).imp().is_visible()
                && !terminal(&app, tid, second).imp().is_visible()
        });
        assert!(terminal(&app, tid, first).imp().is_visible());
        assert!(
            !terminal(&app, tid, second).imp().is_visible(),
            "the zoom-hidden sibling"
        );
        let summary = app
            .workspace()
            .borrow_mut()
            .toggle_maximize(tid, first)
            .expect("restore");
        crate::reconcile::apply(&app, &summary);
        wait_for("the restore never showed the sibling", || {
            terminal(&app, tid, second).imp().is_visible()
        });
        assert!(terminal(&app, tid, second).imp().is_visible());
    }

    /// Hidden is not unfocused; a suspended toplevel hides (Xvfb cannot
    /// suspend, so the seam stands in for the compositor).
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh suspended_hides_but_inactive_does_not"]
    fn suspended_hides_but_inactive_does_not() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.imp().force_toplevel_for_test(Some(false), None);
        assert!(
            term.imp().is_visible(),
            "an inactive window still shows its panes"
        );
        term.imp().force_toplevel_for_test(Some(true), Some(true));
        assert!(!term.imp().is_visible());
        term.imp().force_toplevel_for_test(None, None);
        assert!(term.imp().is_visible());
    }

    /// The X11 window id of `window`'s surface, as xdotool prints it.
    #[cfg(feature = "x11")]
    fn x11_window_id(window: &gtk4::Window) -> String {
        use gtk4::prelude::*;
        let surface = window.surface().expect("a mapped window has a surface");
        let x11 = surface
            .downcast_ref::<gdk4_x11::X11Surface>()
            .expect("the wrapper runs GDK on X11");
        x11.xid().to_string()
    }

    /// Under a real window manager, minimising hides the panes (GTK sets
    /// MINIMIZED and SUSPENDED from `_NET_WM_STATE_HIDDEN`) and restoring shows them.
    #[test]
    #[cfg(feature = "x11")]
    #[ignore = "needs a window manager; run via scripts/gtk-test.sh --wm openbox x11_wm_minimize"]
    fn x11_wm_minimize_pauses_panes() {
        use gtk4::prelude::*;
        let (app, wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let window: gtk4::Window = app.window_widget(wid).expect("window").upcast();
        wait_for("the pane never showed", || term.imp().is_visible());
        let id = x11_window_id(&window);

        crate::test_display::xdotool(&["windowminimize", &id]);
        wait_for("minimising never hid the pane", || !term.imp().is_visible());
        let state = window
            .surface()
            .and_downcast::<gtk4::gdk::Toplevel>()
            .expect("a toplevel")
            .state();
        assert!(
            state.contains(gtk4::gdk::ToplevelState::MINIMIZED),
            "{state:?}"
        );

        crate::test_display::xdotool(&["windowactivate", &id]);
        wait_for("restoring never showed the pane", || {
            term.imp().is_visible()
        });
    }

    /// A pane torn off into a new window listens to that window, and no
    /// handler is left on the old one.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_moved_pane_listens_to_its_new_window_only"]
    fn a_moved_pane_listens_to_its_new_window_only() {
        let (app, wid, tid) = seeded_app();
        let first = focused_pane(&app, tid);
        let moved = split(&app, tid, first);
        let old_window: gtk4::Window = app.window_widget(wid).expect("window").upcast();
        let term = terminal(&app, tid, moved);
        assert_eq!(term.imp().wired_toplevel(), Some(old_window.clone()));

        let torn = app
            .workspace()
            .borrow_mut()
            .tear_off_pane_to_new_window(tid, moved)
            .expect("a tear-off");
        crate::reconcile::apply(&app, &torn);
        await_moved_pane(&app, moved, tid);
        let (new_wid, new_tid) = app
            .workspace()
            .borrow()
            .locate_pane(moved)
            .expect("the pane lives on");
        assert_ne!(new_wid, wid);
        let new_window: gtk4::Window = app.window_widget(new_wid).expect("new window").upcast();
        let term = terminal(&app, new_tid, moved);
        assert_eq!(term.imp().wired_toplevel(), Some(new_window.clone()));
        assert!(term.imp().is_visible());

        let before = term.imp().toplevel_notifications();
        old_window.notify("is-active");
        old_window.notify("suspended");
        assert_eq!(
            term.imp().toplevel_notifications(),
            before,
            "a handler stayed on the old window"
        );
        new_window.notify("is-active");
        new_window.notify("suspended");
        assert_eq!(term.imp().toplevel_notifications(), before + 2);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh blink_needs_focus_an_active_window_and_visibility"]
    fn blink_needs_focus_an_active_window_and_visibility() {
        let (app, wid, first) = seeded_app();
        let bg = background_tab(&app, wid, first);
        let back = terminal(&app, bg, focused_pane(&app, bg));
        assert!(
            !back.imp().blink_running(),
            "a never-focused pane does not blink"
        );

        let term = terminal(&app, first, focused_pane(&app, first));
        term.imp().force_toplevel_for_test(Some(true), None);
        term.imp().on_focus_change(true);
        assert!(term.imp().blink_running());

        term.imp().force_toplevel_for_test(Some(false), None);
        assert!(!term.imp().blink_running(), "inactive window");
        term.imp().force_toplevel_for_test(Some(true), None);
        assert!(term.imp().blink_running());

        term.imp().force_toplevel_for_test(Some(true), Some(true));
        assert!(!term.imp().blink_running(), "suspended toplevel");
        term.imp().force_toplevel_for_test(Some(true), None);
        assert!(term.imp().blink_running());

        activate(&app, wid, bg);
        assert!(!term.imp().blink_running(), "hidden behind another tab");
        activate(&app, wid, first);
        term.imp().on_focus_change(false);
        assert!(!term.imp().blink_running(), "focus left");
    }

    /// Output fed while hidden is neither copied nor counted as painted, and
    /// the reveal draws all of it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_hidden_pane_skips_the_copy_and_the_draw"]
    fn a_hidden_pane_skips_the_copy_and_the_draw() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"\r\nvisible-text\r\n");
        await_frame(&term);
        assert!(shows(&term, "visible-text"));

        term.imp().force_toplevel_for_test(None, Some(true));
        assert!(
            term.imp().snapshot_text().is_empty(),
            "the snapshot is freed on hide"
        );
        let refreshes = term.imp().refresh_count();
        let painted = term.imp().frame.painted_fed.get();
        term.process_output(b"while-hidden\r\n");
        term.imp().queue_draw_for_test();
        // A frame-count wait: a hidden pane must draw nothing in these frames.
        wait_frames(&term, 5);
        assert_eq!(
            term.imp().refresh_count(),
            refreshes,
            "a hidden pane copied its snapshot"
        );
        assert_eq!(
            term.imp().frame.painted_fed.get(),
            painted,
            "a skipped draw counted the output as painted"
        );

        term.imp().force_toplevel_for_test(None, None);
        wait_for("the reveal never drew the whole output", || {
            term.imp().refresh_count() > refreshes
                && shows(&term, "while-hidden")
                && term.imp().frame.painted_fed.get() > painted
        });
        assert!(term.imp().refresh_count() > refreshes, "reveal draws");
        assert!(shows(&term, "while-hidden"), "the reveal copy is whole");
        assert!(shows(&term, "visible-text"));
        assert!(term.imp().frame.painted_fed.get() > painted);
    }

    /// A long flood in a background tab, then reveal: the full copy shows
    /// the end of the flood.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_background_flood_is_drawn_whole_on_reveal"]
    fn a_background_flood_is_drawn_whole_on_reveal() {
        let (app, wid, first) = seeded_app();
        let bg = background_tab(&app, wid, first);
        let back = terminal(&app, bg, focused_pane(&app, bg));
        let refreshes = back.imp().refresh_count();
        let flood: String = (0..2000).map(|i| format!("line {i}\r\n")).collect();
        back.process_output(flood.as_bytes());
        // A frame-count wait: a background tab must copy nothing in these frames.
        wait_frames(&back, 5);
        assert_eq!(
            back.imp().refresh_count(),
            refreshes,
            "a background tab copied its snapshot"
        );
        activate(&app, wid, bg);
        wait_for("the reveal never drew the end of the flood", || {
            shows(&back, "line 1999")
        });
        assert!(back.imp().refresh_count() > refreshes);
    }

    /// An idle program that set mode 2026 and never reset it: the frame
    /// stays frozen for one second, then what it wrote shows.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_stuck_hold_ends_after_a_second"]
    fn a_stuck_hold_ends_after_a_second() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"\x1b[?2026h\r\nheld-back-text");
        await_frame(&term);
        assert!(term.imp().hold_active_for_test());
        assert!(!shows(&term, "held-back-text"), "drawn during the hold");
        wait_for("the hold never ended", || {
            !term.imp().hold_active_for_test() && shows(&term, "held-back-text")
        });
        assert!(
            !term.imp().hold_active_for_test(),
            "the hold outlived its second"
        );
        assert!(shows(&term, "held-back-text"));
    }

    /// A draw during a hold shows the frozen frame, so it must not count
    /// the newer output as painted; ending the hold then draws it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_held_draw_leaves_the_output_unpainted"]
    fn a_held_draw_leaves_the_output_unpainted() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"\x1b[?2026h");
        await_frame(&term);
        assert!(term.imp().hold_active_for_test());
        let painted = term.imp().frame.painted_fed.get();
        let refreshes = term.imp().refresh_count();
        term.process_output(b"\r\nheld-output");
        await_frame(&term);
        assert!(
            term.imp().refresh_count() > refreshes,
            "no draw ran during the hold"
        );
        assert!(!shows(&term, "held-output"), "drawn during the hold");
        assert!(
            term.imp()
                .frame
                .lock_uses
                .borrow()
                .contains(&"no-lock:held"),
            "{:?}",
            term.imp().frame.lock_uses.borrow()
        );
        assert_eq!(
            term.imp().frame.painted_fed.get(),
            painted,
            "a held draw counted output it did not copy"
        );
        term.process_output(b"\x1b[?2026l");
        wait_for("the hold's end never drew the output", || {
            !term.imp().hold_active_for_test() && shows(&term, "held-output")
        });
        assert!(!term.imp().hold_active_for_test());
        assert!(
            shows(&term, "held-output"),
            "the hold's end drew the output"
        );
        assert!(term.imp().frame.painted_fed.get() > painted);
    }

    /// While a young hold stands, no capture runs: the generation of the kept frame does not
    /// move and the held text is not shown.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh during_a_hold_the_last_drawn_frame_stays"]
    fn during_a_hold_the_last_drawn_frame_stays() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"before-hold\r\n");
        await_frame(&term);
        term.process_output(b"\x1b[?2026h");
        assert!(term.imp().hold_active_for_test());
        let generation = term.imp().snapshot().generation();
        term.process_output(b"held-text\r\n");
        await_frame(&term);
        assert_eq!(
            term.imp().snapshot().generation(),
            generation,
            "a capture ran during the hold"
        );
        assert!(shows(&term, "before-hold") && !shows(&term, "held-text"));
        assert_eq!(
            term.imp().refresh_snapshot(),
            imp::Refresh::Held,
            "a refresh during the hold reuses the frame"
        );
    }

    /// A hold ended by the program's own batch draws what was written during it, with no other
    /// output to wake the pane.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_hold_ended_by_a_batch_redraws_without_other_output"]
    fn a_hold_ended_by_a_batch_redraws_without_other_output() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"\x1b[?2026h\r\nbatch-text");
        await_frame(&term);
        assert!(term.imp().hold_active_for_test());
        assert!(!shows(&term, "batch-text"));
        term.process_output(b"\x1b[?2026l");
        wait_for("the batch's end never drew the text", || {
            !term.imp().hold_active_for_test() && shows(&term, "batch-text")
        });
    }

    /// A hidden held pane keeps its rows: the reveal shows the last drawn frame and captures
    /// nothing.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh reveal_during_a_hold_shows_the_last_drawn_frame"]
    fn reveal_during_a_hold_shows_the_last_drawn_frame() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let imp = term.imp();
        term.process_output(b"drawn-before\r\n");
        await_frame(&term);
        term.process_output(b"\x1b[?2026hheld-later");
        await_frame(&term);
        assert!(imp.hold_active_for_test());
        let generation = imp.snapshot().generation();
        imp.release_snapshot();
        assert_eq!(imp.refresh_snapshot(), imp::Refresh::Held);
        assert_eq!(imp.snapshot().generation(), generation, "a capture ran");
        assert!(shows(&term, "drawn-before") && !shows(&term, "held-later"));
    }

    /// A hold ended and begun again between two draws still shows the frame drawn before it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_release_and_rehold_between_draws_shows_the_last_drawn_frame"]
    fn a_release_and_rehold_between_draws_shows_the_last_drawn_frame() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"frame-zero\r\n");
        await_frame(&term);
        term.process_output(b"\x1b[?2026h");
        assert!(term.imp().hold_active_for_test());
        term.process_output(b"\x1b[?2026l\x1b[?2026hnewer-text");
        assert!(term.imp().hold_active_for_test());
        await_frame(&term);
        assert!(
            shows(&term, "frame-zero"),
            "the frame drawn before the hold"
        );
        assert!(!shows(&term, "newer-text"), "text from the second hold");
    }

    /// A frame follows the engine's size while the allocation is taller than the grid the
    /// resize has reached.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh frame_size_follows_the_engine_during_a_pending_resize"]
    fn frame_size_follows_the_engine_during_a_pending_resize() {
        use crate::terminal_widget::imp::GridSize;
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let imp = term.imp();
        await_frame(&term);
        let grid = imp.frame.grid.get().expect("a grid");
        let rows = imp.snapshot().rows();
        imp.frame.grid.set(Some(GridSize {
            rows: grid.rows + 5,
            ..grid
        }));
        imp.refresh_snapshot_blocking();
        assert_eq!(
            imp.snapshot().rows(),
            rows,
            "the frame has the engine's rows"
        );
        imp.frame.grid.set(Some(grid));
        imp.refresh_snapshot_blocking();
        assert_eq!(imp.snapshot().rows(), rows);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh starting_a_selection_ends_the_hold"]
    fn starting_a_selection_ends_the_hold() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"\x1b[?2026h\r\nlive-text");
        await_frame(&term);
        assert!(term.imp().hold_active_for_test());
        term.imp().refresh_snapshot_blocking();
        term.imp().begin_selection((0, 0), 1, false);
        assert!(
            !term.imp().hold_active_for_test(),
            "the user is looking at a frozen frame"
        );
        wait_for("the selection never drew the live text", || {
            shows(&term, "live-text")
        });
        assert!(
            shows(&term, "live-text"),
            "{:?}",
            term.imp().snapshot_text()
        );
    }

    /// The scrollbar and the pointer shape follow the terminal once its
    /// output is drawn, without the wake reading the terminal.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh drawn_output_updates_the_scrollbar_and_pointer"]
    fn drawn_output_updates_the_scrollbar_and_pointer() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let lines: String = (0..200).map(|i| format!("\r\nline {i}")).collect();
        term.process_output(lines.as_bytes());
        let adj = &term.imp().scroll_adjustment;
        wait_for("the scrollbar missed the scrollback", || {
            adj.upper() >= 200.0 && adj.value() + adj.page_size() == adj.upper()
        });
        assert!(adj.upper() >= 200.0, "the scrollbar missed the scrollback");
        assert_eq!(
            adj.value() + adj.page_size(),
            adj.upper(),
            "not at the bottom"
        );
        let da = term.imp().surface.borrow().clone().expect("pane surface");
        let cursor = |da: &crate::pane_surface::PaneSurface| {
            da.cursor().and_then(|c| c.name()).map(|n| n.to_string())
        };
        assert_eq!(cursor(&da).as_deref(), Some("text"));
        term.process_output(b"\x1b[?1000h");
        wait_for("mouse tracking never changed the pointer", || {
            cursor(&da).as_deref() == Some("default")
        });
        assert_eq!(cursor(&da).as_deref(), Some("default"), "mouse tracking on");
        term.process_output(b"\x1b[?1000l");
        wait_for("mouse tracking off never changed the pointer", || {
            cursor(&da).as_deref() == Some("text")
        });
        assert_eq!(cursor(&da).as_deref(), Some("text"), "mouse tracking off");
    }

    /// Dragging the scrollbar is a user scroll, like the wheel: it ends the hold.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh dragging_the_scrollbar_ends_the_hold"]
    fn dragging_the_scrollbar_ends_the_hold() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let lines: String = (0..200).map(|i| format!("\r\nline {i}")).collect();
        term.process_output(lines.as_bytes());
        await_frame(&term);
        term.process_output(b"\x1b[?2026h\r\nlive-text");
        await_frame(&term);
        assert!(term.imp().hold_active_for_test());
        let adj = &term.imp().scroll_adjustment;
        assert!(
            adj.upper() > adj.page_size(),
            "no scrollback to drag through"
        );
        adj.set_value(adj.value() - 10.0);
        assert!(
            !term.imp().hold_active_for_test(),
            "the user is looking at a frozen frame"
        );
    }

    /// Splitting a one-pane tab reserves the header: the first pane's grid
    /// loses the header's rows although nothing in its allocation says so,
    /// and the PTY is resized to the new grid and pixel height.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_surface_inset_resize"]
    fn pane_surface_inset_resize() {
        let (app, _wid, tid) = seeded_app();
        let first = focused_pane(&app, tid);
        let term = terminal(&app, tid, first);
        let before = term.imp().frame.grid.get().expect("a sized grid");
        split(&app, tid, first);

        let geometry = term
            .imp()
            .surface
            .borrow()
            .as_ref()
            .expect("a pane surface")
            .geometry();
        assert_eq!(
            geometry.top_inset_px,
            crate::pane_surface::inset_px(crate::tab::HEADER_HEIGHT, geometry.scale)
        );
        let metrics = term.imp().cell_metrics().expect("the presenter's metrics");
        let after = term.imp().frame.grid.get().expect("a sized grid");
        assert_eq!(
            (after.rows, after.cols),
            metrics.grid_size(geometry.size_px, geometry.top_inset_px)
        );
        assert!(
            after.rows < metrics.grid_size(geometry.size_px, 0).0,
            "the header costs rows"
        );
        assert!(after.rows <= before.rows);
        let live = term
            .imp()
            .with_terminal(LockSite::Other, |t| {
                let size = t.engine().size();
                (usize::from(size.rows), usize::from(size.cols))
            })
            .expect("the terminal");
        assert_eq!(
            live,
            (after.rows, after.cols),
            "the terminal follows the grid"
        );
        let span = |cells: usize, px: u32| u32::try_from(cells).expect("small grid") * px;
        assert_eq!(
            (u32::from(after.pty_px.0), u32::from(after.pty_px.1)),
            (
                span(after.cols, metrics.width),
                span(after.rows, metrics.height)
            ),
            "the PTY's pixels are the grid's, without the header or the slivers"
        );
        let reported = term
            .imp()
            .with_terminal(LockSite::Other, |t| {
                // CSI 14 t answers `CSI 4 ; height ; width t`.
                t.feed(b"\x1b[14t");
                let mut replies = tililix_term::term::Replies::default();
                t.take_replies(&mut replies);
                let reply: Vec<u8> = replies.iter().flatten().copied().collect();
                let text = String::from_utf8(reply).expect("ASCII reply");
                let mut parts = text
                    .trim_start_matches("\x1b[4;")
                    .trim_end_matches('t')
                    .split(';')
                    .map(|n| n.parse::<u32>().expect("a number"));
                let (height, width) = (parts.next().expect("height"), parts.next().expect("width"));
                (width, height)
            })
            .expect("the terminal");
        assert_eq!(
            reported,
            (u32::from(after.pty_px.0), u32::from(after.pty_px.1)),
            "CSI 14t reports what the PTY says"
        );
        assert_eq!(term.margin_top(), 0, "the surface covers the header strip");
    }

    /// Ctrl+click reads the screen at the press, not the URL cached at the last
    /// pointer motion: text concealed since the hover opens nothing.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh url_ctrl_click_reads_the_screen"]
    fn url_ctrl_click_reads_the_screen_at_the_press() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"see https://example.com now");
        await_frame(&term);
        let g = term.imp().hit_geometry().expect("a font and a size");
        let (cw, ch) = (f64::from(g.cell_px.0), f64::from(g.cell_px.1));
        let (x, y) = (
            6.5 * cw / g.scale,
            (f64::from(g.top_inset_px) + 0.5 * ch) / g.scale,
        );
        term.imp().update_hovered_url(x, y);
        assert_eq!(
            term.imp().link_at_press(x, y).map(|l| l.url).as_deref(),
            Some("https://example.com"),
            "hovered and visible"
        );
        // Concealed in place; the pointer does not move.
        term.process_output(b"\r\x1b[8msee https://example.com now\x1b[28m");
        await_frame(&term);
        assert_eq!(
            term.imp().link_at_press(x, y).map(|l| l.url),
            None,
            "nothing visible to open"
        );
    }

    /// Below the inset, rows start at the grid origin; the header strip itself
    /// maps to no cell.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh top_inset_hit_testing"]
    fn top_inset_hit_testing() {
        let (app, _wid, tid) = seeded_app();
        let first = focused_pane(&app, tid);
        split(&app, tid, first);
        let term = terminal(&app, tid, first);
        let geometry = term.imp().hit_geometry().expect("a font and a size");
        assert!(geometry.top_inset_px > 0, "a split reserves the header");
        let (top, _) = geometry.grid_span_logical();
        let cell = geometry.cell_height_logical();
        assert_eq!(geometry.cell_at(2.0, top - 1.0), None, "header strip");
        assert_eq!(geometry.cell_at(2.0, top + 0.5), Some((0, 0)));
        assert_eq!(geometry.cell_at(2.0, top + cell * 1.5), Some((1, 0)));
    }

    /// A new pane's first frame already carries its profile: the pushed pane
    /// background (scheme background, no tint, global opacity), the scheme's
    /// foreground in the snapshot, and the profile's ligature switch (applied
    /// by `create_terminal`). Nothing waits for a re-apply.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_new_pane_draws_its_scheme_from_the_first_frame"]
    fn a_new_pane_draws_its_scheme_from_the_first_frame() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let app = Application::default();
        let mut config = tililix_core::Config::default();
        // `Config::default()` holds no profile: insert the default one.
        let name = config.default_profile.clone();
        config.profiles.insert(
            name,
            tililix_core::Profile {
                ligatures: false,
                ..tililix_core::Profile::default()
            },
        );
        app.set_config_for_test(config);
        crate::cli_ops::open_window(&app, None);
        wait_for("the first pane never drew", || first_pane_drawn(&app));
        let tid = app.workspace().borrow().windows()[0].tabs[0];
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let config = app.config();
        let (profile, _) =
            tililix_core::resolve_profile(None, &config.default_profile, &config.profiles);
        let themes = app.themes();
        let (scheme, _) =
            tililix_core::color_scheme::resolve_color_scheme(&profile.color_scheme, &themes);

        let pushed = term.pane_background().expect("the tab pushed a background");
        assert_eq!(
            pushed,
            tililix_core::pane_background(
                scheme.background,
                None,
                config.appearance.background_opacity
            )
        );
        let first = term
            .imp()
            .frame
            .first_params
            .borrow()
            .clone()
            .expect("a frame was drawn");
        assert_eq!(
            first.background,
            tililix_render::types::SrgbAlpha {
                rgb: [pushed.rgb.r, pushed.rgb.g, pushed.rgb.b],
                alpha: pushed.alpha,
            },
            "the first frame used the pushed background"
        );
        assert!(
            !first.ligatures,
            "the profile's switch reached the first frame"
        );
        let fg = term.imp().snapshot().colors().fg;
        assert_eq!(
            (fg.r, fg.g, fg.b),
            (
                scheme.foreground.r,
                scheme.foreground.g,
                scheme.foreground.b
            )
        );
        let renders = term
            .imp()
            .surface
            .borrow()
            .as_ref()
            .expect("a pane surface")
            .with_presenter(|p| p.counters().renders);
        assert!(renders >= 1, "the presenter rendered");
    }

    /// A hidden pane keeps only its last presented texture (no row state,
    /// instances or Kitty textures); its first frame on reveal rebuilds every
    /// row.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh terminal_hidden_pane_memory"]
    fn terminal_hidden_pane_memory() {
        let (app, wid, first) = seeded_app();
        let term = terminal(&app, first, focused_pane(&app, first));
        let surface = term.imp().surface.borrow().clone().expect("a pane surface");
        let other = background_tab(&app, wid, first);
        activate(&app, wid, other);
        assert!(!term.imp().is_visible(), "precondition: the pane is hidden");

        let hidden = surface.with_presenter(|p| p.counters()).memory;
        let (w, h) = surface.geometry().size_px;
        assert_eq!(hidden.textures, 1, "only the last presented texture");
        assert_eq!(hidden.texture_bytes, u64::from(w) * u64::from(h) * 4);
        assert_eq!(
            (
                hidden.row_state_bytes,
                hidden.instance_bytes,
                hidden.image_texture_bytes
            ),
            (0, 0, 0)
        );

        let renders = surface.with_presenter(|p| p.counters()).renders;
        activate(&app, wid, first);
        wait_for("the reveal never rendered", || {
            surface.with_presenter(|p| p.counters()).renders > renders
        });
        let shown = surface.with_presenter(|p| p.counters());
        let rows = term.imp().snapshot().rows() as u32;
        assert_eq!(
            shown.last_stats.rows_rebuilt, rows,
            "the first frame on reveal rebuilds every row"
        );
    }

    /// Rewriting the config file's `ligatures` and one `font_features`
    /// switch, then reloading it, changes the pane's next frame.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh hot_reload_reaches_frame_params"]
    fn hot_reload_reaches_frame_params() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        // The reload reads XDG_CONFIG_HOME: keep it off the developer's file.
        let home = std::env::temp_dir().join(format!("tililix-hot-reload-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let path = crate::config_watcher::config_path();
        assert!(path.starts_with(&home));
        std::fs::create_dir_all(path.parent().expect("a config dir")).expect("config dir");
        let write = |ligatures: bool, zero: Option<bool>| -> tililix_core::Config {
            let mut text = format!(
                "default_profile = \"main\"\n\n[profiles.main]\n\
                 font_family = \"Fira Code\"\nfont_size = 11.0\nligatures = {ligatures}\n"
            );
            if let Some(on) = zero {
                text.push_str(&format!("\n[profiles.main.font_features]\nzero = {on}\n"));
            }
            std::fs::write(&path, &text).expect("config written");
            let (config, warnings) = tililix_core::Config::from_toml(&text);
            assert!(warnings.is_empty(), "{warnings:?}\n{text}");
            config
        };

        let app = Application::default();
        app.set_config_for_test(write(true, None));
        crate::cli_ops::open_window(&app, None);
        wait_for("the first pane never drew", || first_pane_drawn(&app));
        let tid = app.workspace().borrow().windows()[0].tabs[0];
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let before = term.last_frame_params().expect("a frame");
        assert!(before.ligatures);

        write(false, Some(true));
        app.reload_config();
        wait_for("the reload never reached a frame", || {
            term.last_frame_params().is_some_and(|p| !p.ligatures)
        });
        let after = term.last_frame_params().expect("a frame");
        let _ = std::fs::remove_dir_all(&home);

        assert!(!after.ligatures, "the reloaded switch reached the frame");
        assert_ne!(
            after.feature_set, before.feature_set,
            "another feature list"
        );
    }

    /// With mouse tracking on, a press or a wheel turn over the header strip
    /// is not reported to the program (it maps to no cell), nor is that
    /// press's release; a press on the grid and its release are.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh inset_strip_presses_and_wheel_are_not_reported"]
    fn inset_strip_presses_and_wheel_are_not_reported() {
        let (app, _wid, tid) = seeded_app();
        let first = focused_pane(&app, tid);
        split(&app, tid, first);
        let term = terminal(&app, tid, first);
        term.imp()
            .with_terminal(LockSite::Other, |t| t.feed(b"\x1b[?1000h"));
        let geometry = term.imp().hit_geometry().expect("a font and a size");
        let (top, _) = geometry.grid_span_logical();
        assert!(top > 0.0, "precondition: a split reserves the header");
        let recorder = Arc::new(ThreadRecorder(Mutex::new(Vec::new())));
        term.pty_writer().set_observer(Some(recorder.clone()));
        let written = || recorder.0.lock().expect("recorder").len();
        let none = gdk4::ModifierType::empty();
        let press = crate::input::MouseAction::Press;

        assert!(
            term.imp()
                .forward_mouse_button(1, press, 2.0, top - 1.0, none),
            "a tracked press is consumed"
        );
        term.imp().on_wheel(1.0, (2.0, top - 1.0), none);
        let release = crate::input::MouseAction::Release;
        assert!(
            term.imp()
                .forward_mouse_button(1, release, 2.0, top + 1.0, none),
            "the swallowed press's release is consumed too"
        );
        assert_eq!(written(), 0, "nothing reported from the header strip");
        term.imp()
            .forward_mouse_button(1, press, 2.0, top + 1.0, none);
        assert_eq!(written(), 1, "a press on the grid is reported");
        term.imp()
            .forward_mouse_button(1, release, 2.0, top + 1.0, none);
        assert_eq!(written(), 2, "and so is its release");
    }
}

/// A pane holds no background until its tab pushes one, then the last push.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh pane_background_holds_the_last_push"]
fn pane_background_holds_the_last_push() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    assert_eq!(
        widget.pane_background(),
        None,
        "nothing is pushed at construction"
    );

    let dark = tililix_core::pane_background(
        tililix_core::HexColor {
            r: 40,
            g: 40,
            b: 40,
        },
        None,
        0.92,
    );
    let light = tililix_core::pane_background(
        tililix_core::HexColor {
            r: 250,
            g: 250,
            b: 240,
        },
        Some(((200, 40, 40), 0.3)),
        1.0,
    );
    widget.set_pane_background(dark);
    assert_eq!(widget.pane_background(), Some(dark));
    widget.set_pane_background(light);
    widget.set_pane_background(light);
    assert_eq!(widget.pane_background(), Some(light), "the last push wins");
}

/// The pane draws through its PaneSurface: a frame reaches the GL presenter,
/// sized to the surface, with the applied font's feature set, and the grid
/// fits the surface below its inset.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_terminal_renders_through_the_gl_presenter"]
fn a_terminal_renders_through_the_gl_presenter() {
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
    wait_for("the pane never rendered", || {
        let rendered = widget
            .imp()
            .surface
            .borrow()
            .as_ref()
            .is_some_and(|s| s.with_presenter(|p| p.counters().renders) >= 1);
        rendered && widget.last_frame_params().is_some()
    });

    let surface = widget
        .imp()
        .surface
        .borrow()
        .clone()
        .expect("a pane surface");
    let renders = surface.with_presenter(|p| p.counters().renders);
    let params = widget
        .last_frame_params()
        .expect("a frame reached the presenter");
    let font = widget.imp().frame.font.get().expect("an applied font");
    let metrics = widget
        .imp()
        .cell_metrics()
        .expect("the presenter's metrics");
    let grid = widget.imp().frame.grid.get().expect("a sized grid");
    let geometry = surface.geometry();
    window.close();

    assert!(renders >= 1, "the presenter never rendered");
    assert_eq!(params.size_px, geometry.size_px);
    assert_eq!(params.feature_set, font.feature_set);
    assert_eq!(
        (grid.rows, grid.cols),
        metrics.grid_size(geometry.size_px, geometry.top_inset_px)
    );
}

/// Queues a paint of every surface on each frame-clock tick until `n` ticks
/// passed (10 s cap), then removes the tick callback.
fn paint_for_ticks(surfaces: &[crate::pane_surface::PaneSurface], n: u32) {
    use gtk4::prelude::*;
    let seen = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let counter = std::rc::Rc::clone(&seen);
    let all = surfaces.to_vec();
    let id = surfaces[0].add_tick_callback(move |_, _| {
        for surface in &all {
            surface.queue_draw();
        }
        counter.set(counter.get() + 1);
        glib::ControlFlow::Continue
    });
    let done = pump_until(Duration::from_secs(10), || seen.get() >= n);
    id.remove();
    assert!(done, "only {} of {n} frame-clock ticks", seen.get());
}

/// A presented window holding `count` quiet terminals in a grid, with their
/// surfaces. Another window holds the focus, so the panes' window is
/// inactive and no cursor blinks.
fn presented_quiet_panes(
    count: usize,
) -> (
    gtk4::Window,
    Vec<TerminalWidget>,
    Vec<crate::pane_surface::PaneSurface>,
) {
    use gtk4::prelude::*;
    let grid = gtk4::Grid::new();
    grid.set_row_homogeneous(true);
    grid.set_column_homogeneous(true);
    let side = (count as f64).sqrt().ceil() as i32;
    let widgets: Vec<TerminalWidget> = (0..count).map(|_| quiet_widget()).collect();
    for (i, widget) in widgets.iter().enumerate() {
        grid.attach(widget, i as i32 % side, i as i32 / side, 1, 1);
    }
    let window = gtk4::Window::new();
    window.set_default_size(1200, 800);
    window.set_child(Some(&grid));
    window.present();
    wait_for("the panes never drew", || {
        widgets.iter().all(|w| w.last_frame_params().is_some())
    });
    // Without a window manager GTK treats the presented window as active and
    // focuses its first pane, whose cursor would blink. A second window takes
    // the focus, so the panes' window stays inactive; the process exit
    // closes it.
    let other = gtk4::Window::new();
    other.set_default_size(10, 10);
    other.present();
    wait_for("the other window never took the focus", || {
        other.is_active() && !window.is_active()
    });
    let surfaces = widgets
        .iter()
        .map(|w| w.imp().surface.borrow().clone().expect("a pane surface"))
        .collect();
    (window, widgets, surfaces)
}

/// The presenter's counters of one surface.
fn presenter_counters(
    surface: &crate::pane_surface::PaneSurface,
) -> crate::presenter::PresenterCounters {
    surface.with_presenter(|p| p.counters())
}

/// An unchanged frame key renders nothing over 120 frame-clock ticks of
/// paints; a selection change alone (it does not move the generation)
/// renders once.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh terminal_frame_key_unchanged"]
fn terminal_frame_key_unchanged() {
    use gtk4::prelude::*;
    crate::test_display::init_test_display();
    let (window, widgets, surfaces) = presented_quiet_panes(1);
    paint_for_ticks(&surfaces, 10);
    let before = presenter_counters(&surfaces[0]);
    paint_for_ticks(&surfaces, 120);
    let idle = presenter_counters(&surfaces[0]);
    widgets[0].imp().set_selection((0, 0), (0, 2));
    paint_for_ticks(&surfaces, 10);
    let selected = presenter_counters(&surfaces[0]);
    window.close();

    assert_eq!(idle.renders, before.renders, "unchanged input rendered");
    assert!(idle.reused > before.reused, "the surface asked for frames");
    assert_eq!(
        selected.renders,
        idle.renders + 1,
        "a selection change alone renders once"
    );
}

/// Sixteen idle panes in an unfocused window render nothing over 120 ticks.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh terminal_idle_16_unfocused"]
fn terminal_idle_16_unfocused() {
    use gtk4::prelude::*;
    crate::test_display::init_test_display();
    let (window, _widgets, surfaces) = presented_quiet_panes(16);
    paint_for_ticks(&surfaces, 10);
    let renders = |surfaces: &[crate::pane_surface::PaneSurface]| -> u64 {
        surfaces.iter().map(|s| presenter_counters(s).renders).sum()
    };
    let before = renders(&surfaces);
    paint_for_ticks(&surfaces, 120);
    let after = renders(&surfaces);
    let active = window.is_active();
    window.close();

    assert!(!active, "precondition: the window is unfocused");
    assert_eq!(after, before, "idle panes rendered");
}

/// In steady state after output, a pane holds at most the pool of three
/// presentation textures plus the scene target.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh terminal_texture_bytes"]
fn terminal_texture_bytes() {
    use gtk4::prelude::*;
    crate::test_display::init_test_display();
    let (window, widgets, surfaces) = presented_quiet_panes(1);
    for i in 0..20 {
        let line = format!("line {i}\r\n");
        widgets[0]
            .imp()
            .with_terminal(LockSite::Other, |t| t.feed(line.as_bytes()));
        paint_for_ticks(&surfaces, 2);
    }
    paint_for_ticks(&surfaces, 30);
    let memory = presenter_counters(&surfaces[0]).memory;
    let (w, h) = surfaces[0].geometry().size_px;
    window.close();

    assert!(memory.texture_bytes > 0, "the pane holds a texture");
    assert!(
        memory.texture_bytes <= 4 * u64::from(w) * u64::from(h) * 4,
        "{} bytes for a {w}×{h} px pane",
        memory.texture_bytes
    );
}

/// A scheme whose cursor colour differs from its foreground hands that
/// colour to the frame: the snapshot the renderer reads carries it.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_scheme_cursor_colour_reaches_the_frame"]
fn a_scheme_cursor_colour_reaches_the_frame() {
    use gtk4::prelude::*;
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let mut scheme = tililix_core::color_scheme::bundled_color_schemes()
        .get(tililix_core::DEFAULT_SCHEME)
        .expect("the default scheme is bundled")
        .clone();
    scheme.cursor = tililix_core::HexColor {
        r: 250,
        g: 20,
        b: 120,
    };
    assert_ne!(scheme.cursor, scheme.foreground);
    widget.apply_profile_scheme(&scheme);
    let window = gtk4::Window::new();
    window.set_default_size(400, 200);
    window.set_child(Some(&widget));
    window.present();
    wait_for("no frame was drawn", || {
        widget.last_frame_params().is_some()
    });
    let cursor = widget.imp().snapshot().colors().cursor;
    let drawn = widget.last_frame_params().is_some();
    window.close();

    assert!(drawn, "a frame was drawn");
    assert_eq!(cursor.map(|c| (c.r, c.g, c.b)), Some((250, 20, 120)));
}

/// The pushed background is also the surface's fallback colour, so a pane
/// never drawn (the thumbnail or preview of a hidden tab) shows it.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_pushed_background_is_the_fallback_before_any_frame"]
fn a_pushed_background_is_the_fallback_before_any_frame() {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let bg = tililix_core::pane_background(
        tililix_core::HexColor {
            r: 12,
            g: 34,
            b: 56,
        },
        None,
        0.8,
    );
    widget.set_pane_background(bg);
    assert!(widget.last_frame_params().is_none(), "never drawn");
    assert_eq!(
        widget.imp().frame.fallback.get(),
        Some(tililix_render::types::SrgbAlpha {
            rgb: [12, 34, 56],
            alpha: bg.alpha,
        })
    );
}

/// A font the presenter refuses is not kept as the pane's request, so
/// applying it again retries instead of being skipped as unchanged. With
/// Fontconfig offering no font at all, every font is refused.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_refused_font_is_not_kept"]
fn a_refused_font_is_not_kept() {
    let dir = std::env::temp_dir().join(format!("tililix-no-fonts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let conf = dir.join("fonts.conf");
    std::fs::write(
        &conf,
        "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"fonts.dtd\">\n<fontconfig></fontconfig>\n",
    )
    .expect("an empty fonts.conf");
    std::env::set_var("FONTCONFIG_FILE", &conf);
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let before = widget.font_family();
    assert!(
        widget.imp().frame.font.get().is_none(),
        "precondition: no font can be applied"
    );
    let refused = tililix_core::Profile {
        font_family: "Tililix Refused".into(),
        ..tililix_core::Profile::default()
    };
    widget.apply_font_config(&refused);
    let after = widget.font_family();
    let _ = std::fs::remove_dir_all(&dir);

    assert_ne!(before, "Tililix Refused");
    assert_eq!(after, before, "the refused request is not stored");
}

/// A pane whose very first font is refused shows Fontconfig's monospace at
/// the requested size instead of staying blank; the refused request is kept
/// out, so applying it again still retries it.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_refused_first_font_falls_back"]
fn a_refused_first_font_falls_back_to_monospace() {
    use crate::presenter::test_support::{pump_until, refuse_family};
    use gtk4::prelude::*;
    crate::test_display::init_test_display();
    refuse_family(Some("Tililix Refused"));
    // A profile font is applied by `apply_font_config`, not at construction.
    set_profile_font_family(Some("Tililix Refused".into()));
    let widget = quiet_widget();
    assert!(widget.imp().frame.font.get().is_none(), "no font yet");
    let window = gtk4::Window::new();
    window.set_child(Some(&widget));
    window.present();

    let refused = tililix_core::Profile {
        font_family: "Tililix Refused".into(),
        ..tililix_core::Profile::default()
    };
    widget.apply_font_config(&refused);
    assert!(
        widget.imp().frame.font.get().is_some(),
        "the pane has no font: it stays blank"
    );
    assert!(widget.imp().cell_metrics().is_some());
    assert!(
        pump_until(Duration::from_secs(5), || widget
            .imp()
            .frame
            .grid
            .get()
            .is_some()),
        "the grid never followed the fallback font"
    );
    refuse_family(None);
    window.close();
}

/// A font refused after the scale moved keeps the previous one, yet the grid
/// (and so the PTY) still follows the surface, and the new scale is recorded
/// so later resizes do not retry the font before sizing the grid.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_font_refused_at_a_new_scale"]
fn a_font_refused_at_a_new_scale_still_resizes_the_grid() {
    use crate::presenter::test_support::{pump_until, refuse_family};
    use gtk4::prelude::*;
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    widget.set_size_request(300, 200);
    let window = gtk4::Window::new();
    window.set_resizable(false);
    window.set_child(Some(&widget));
    window.present();
    let grid = || widget.imp().frame.grid.get();
    assert!(pump_until(Duration::from_secs(5), || grid().is_some()));
    let before = grid().expect("a sized grid");

    // As if the font had been applied at another scale: the next geometry
    // change re-applies it, and the presenter refuses it.
    let mut stale = widget.imp().frame.font.get().expect("a font");
    let scale = stale.scale;
    stale.scale += 1.0;
    widget.imp().frame.font.set(Some(stale));
    refuse_family(Some(&widget.font_family()));
    widget.set_size_request(600, 400);
    let grew = pump_until(Duration::from_secs(5), || {
        grid().is_some_and(|g| g.cols > before.cols && g.rows > before.rows)
    });
    refuse_family(None);
    assert!(grew, "the grid stopped following the surface: {:?}", grid());
    assert_eq!(
        widget.imp().frame.font.get().map(|f| f.scale),
        Some(scale),
        "the refused scale change was not recorded"
    );
    window.close();
}

/// Per-pane font zoom in a real window.
mod zoom_tests {
    use super::visibility_tests::{focused_pane, seeded_app, split, terminal};
    use super::*;
    use gtk4::prelude::*;

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_refused_zoom_signal_shows_the_toast"]
    fn a_refused_zoom_signal_shows_the_toast() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let window = term
            .root()
            .and_then(|root| root.dynamic_cast::<crate::window::Window>().ok())
            .expect("the pane's window");
        let (layer, _) = window.toast_layer_and_overview();
        let shown = || {
            layer
                .live()
                .into_iter()
                .filter(|t| {
                    t.texts()
                        .iter()
                        .any(|s| s == crate::notifications::NO_ZOOM_ROOM_TOAST_TITLE)
                })
                .count()
        };
        assert_eq!(shown(), 0);
        term.emit_by_name::<()>("zoom-refused", &[]);
        assert!(
            pump_until(Duration::from_secs(5), || shown() == 1),
            "no toast after the signal"
        );
    }

    /// A zoom-in that would leave the pane under the pane minimum keeps the level and
    /// shows the toast; a zoom-out from the border works.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_zoom_in_without_room_is_refused"]
    fn a_zoom_in_without_room_is_refused_and_a_zoom_out_still_works() {
        let (app, _wid, tid) = seeded_app();
        let pane = focused_pane(&app, tid);
        // The window chrome alone is wider than the pane minimum: crowd the
        // pane with neighbours so its own floor is what bounds the zoom.
        for _ in 0..3 {
            split(&app, tid, pane);
        }
        let term = terminal(&app, tid, pane);
        let window = term
            .root()
            .and_then(|root| root.dynamic_cast::<crate::window::Window>().ok())
            .expect("the pane's window");
        // Asking for 10x10 leaves the window at the pane minimum's size.
        window.set_default_size(10, 10);
        wait_for("the window never shrank", || {
            term.imp().frame.grid.get().is_some_and(|g| g.cols < 60)
        });
        let grid = || term.imp().frame.grid.get().expect("a sized grid");
        let mut refused_at = None;
        for _ in 0..30 {
            let before = term.font_zoom();
            term.zoom_in();
            if term.font_zoom() == before {
                refused_at = Some(before);
                break;
            }
            let g = grid();
            assert!(
                g.cols >= tililix_core::MIN_PANE_COLS && g.rows >= tililix_core::MIN_PANE_ROWS,
                "zoom {} gave {}x{}",
                term.font_zoom().percent(),
                g.cols,
                g.rows
            );
        }
        let at = refused_at.expect("a window at the pane minimum runs out of room before 300%");
        assert!(at < tililix_core::FontZoom::MAX);
        assert_eq!(term.font_zoom(), at, "the level is kept");

        let (layer, _) = window.toast_layer_and_overview();
        let shown = || {
            layer
                .live()
                .into_iter()
                .filter(|t| {
                    t.texts()
                        .iter()
                        .any(|s| s == crate::notifications::NO_ZOOM_ROOM_TOAST_TITLE)
                })
                .count()
        };
        assert!(
            pump_until(Duration::from_secs(5), || shown() == 1),
            "no refusal toast"
        );

        term.zoom_out();
        assert_eq!(
            term.font_zoom(),
            at.zoom_out(),
            "zoom-out at the border works"
        );
    }

    /// The surface's minimum is [`tililix_core::MIN_PANE_COLS`] x [`tililix_core::MIN_PANE_ROWS`] cells of the applied font plus the
    /// header strip, and follows a zoom and the header inset of a split.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_pane_minimum_follows_the_font_and_the_header"]
    fn the_pane_minimum_follows_the_font_and_the_header() {
        let (app, _wid, tid) = seeded_app();
        let pane = focused_pane(&app, tid);
        let term = terminal(&app, tid, pane);
        let surface = term.imp().surface.borrow().clone().expect("a pane surface");
        let expected = || {
            let metrics = term.imp().cell_metrics().expect("an applied font");
            let g = surface.geometry();
            crate::pane_surface::min_size_logical(
                &metrics,
                tililix_core::MIN_PANE_COLS,
                tililix_core::MIN_PANE_ROWS,
                g.top_inset_px,
                g.scale,
            )
        };
        let reported = || {
            (
                surface.measure(gtk4::Orientation::Horizontal, -1).0,
                surface.measure(gtk4::Orientation::Vertical, -1).0,
            )
        };
        let start = reported();
        assert_eq!(start, expected());
        assert!(start.0 > 0 && start.1 > 0, "a font gives a minimum");

        term.zoom_in();
        let zoomed = reported();
        assert_eq!(zoomed, expected());
        assert!(zoomed.0 > start.0 && zoomed.1 > start.1, "bigger cells");

        // A second pane puts the header strip over this one.
        split(&app, tid, pane);
        wait_for("the header inset never reached the minimum", || {
            reported().1 > zoomed.1
        });
        assert_eq!(reported(), expected());
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh zoom_resizes_the_grid_and_the_reset_item_restores_it"]
    fn zoom_resizes_the_grid_and_the_reset_item_restores_it() {
        let (app, _wid, tid) = seeded_app();
        let pane = focused_pane(&app, tid);
        let term = terminal(&app, tid, pane);
        let status = app
            .tab_widget(tid)
            .and_then(|tab| tab.pane_status_widgets(pane))
            .expect("status widgets");
        let grid = || term.imp().frame.grid.get().expect("a sized grid");
        let before = grid();
        let height = term.cell_height().expect("an applied font");
        assert!(status.corner_zoom_reset().is_none(), "shown at 100%");

        // The tab's action zooms its focused pane.
        term.activate_action("terminal.zoom-in", None)
            .expect("the zoom-in action");
        wait_for("the zoom never reached the grid", || {
            term.imp()
                .frame
                .grid
                .get()
                .is_some_and(|g| g.cols < before.cols)
                && term.cell_height().is_some_and(|h| h > height)
                && status.corner_zoom_reset().is_some()
        });
        assert_eq!(term.font_zoom().percent(), 110);
        let zoomed = grid();
        assert!(
            term.cell_height().expect("an applied font") > height,
            "the cell did not grow"
        );
        assert!(zoomed.cols < before.cols, "{zoomed:?} vs {before:?}");
        let (button, text) = status.corner_zoom_reset().expect("the reset item");
        assert_eq!(text, "110%");

        button.emit_clicked();
        wait_for("the reset never restored the grid", || {
            term.font_zoom() == tililix_core::FontZoom::DEFAULT
                && grid() == before
                && term.cell_height() == Some(height)
                && status.corner_zoom_reset().is_none()
        });
        assert_eq!(term.font_zoom(), tililix_core::FontZoom::DEFAULT);
        assert_eq!(grid(), before);
        assert_eq!(term.cell_height(), Some(height));
        assert!(status.corner_zoom_reset().is_none(), "shown at 100%");

        term.zoom_in();
        let new_pane = split(&app, tid, pane);
        assert_eq!(
            terminal(&app, tid, new_pane).font_zoom(),
            tililix_core::FontZoom::DEFAULT,
            "a new split starts at 100%"
        );
        assert_eq!(
            term.font_zoom().percent(),
            110,
            "the split pane keeps its zoom"
        );
    }

    /// The size hint skips a pane's first size, then shows the grid after a
    /// resize and the zoom with it after a zoom, unless switched off; a copy
    /// shows a "Copied to clipboard" toast with no origin line, and a second
    /// copy replaces it with a fresh one, leaving the pane's pending
    /// notification toast up. Neither the hint nor any
    /// passive corner item takes the pointer, yet a pick on the zoom reset
    /// reaches it. Pill and toast are checked as soon as they show, never
    /// against their timeout.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh size_hint_and_copy_toast"]
    fn size_hint_and_copy_toast() {
        use crate::presenter::test_support::pump_until;
        let (app, _wid, tid) = seeded_app();
        let pane = focused_pane(&app, tid);
        let term = terminal(&app, tid, pane);
        let status = app
            .tab_widget(tid)
            .and_then(|tab| tab.pane_status_widgets(pane))
            .expect("status widgets");
        let hint_for = |zoom: Option<tililix_core::FontZoom>| {
            let grid = term.imp().frame.grid.get().expect("a sized grid");
            tililix_core::size_hint_text(grid.cols, grid.rows, zoom)
        };
        let hint_shows = |zoom| {
            pump_until(Duration::from_secs(5), || {
                status.size_hint_shown() == Some(hint_for(zoom))
            })
        };
        assert_eq!(status.size_hint_shown(), None, "the first size showed");
        // The pane's first sizes are silent while it settles after the map; end that window
        // instead of waiting it out.
        term.imp().size_hint.borrow_mut().on_mapped(
            Instant::now()
                .checked_sub(Duration::from_secs(60))
                .expect("an instant a minute ago"),
        );

        term.set_size_request(term.width() + 160, term.height() + 80);
        assert!(hint_shows(None), "resize: {:?}", status.size_hint_shown());

        term.zoom_in();
        let zoom = term.font_zoom();
        assert_eq!(zoom.percent(), 110);
        assert!(
            hint_shows(Some(zoom)),
            "zoom: {:?}",
            status.size_hint_shown()
        );
        assert!(
            status
                .size_hint_shown()
                .is_some_and(|text| text.starts_with("110% · ")),
            "{:?}",
            status.size_hint_shown()
        );

        assert!(!status.size_hint_can_target(), "the hint takes the pointer");
        assert!(
            !status.corner_can_target(),
            "a passive item takes the pointer"
        );
        let (button, _) = status.corner_zoom_reset().expect("the reset item");
        let wrapper = button
            .ancestor(gtk4::Overlay::static_type())
            .expect("the pane wrapper");
        let bounds = button.compute_bounds(&wrapper).expect("reset bounds");
        let centre = bounds.center();
        let picked = wrapper
            .pick(
                f64::from(centre.x()),
                f64::from(centre.y()),
                gtk4::PickFlags::DEFAULT,
            )
            .expect("something at the reset item");
        assert!(
            picked == *button.upcast_ref::<gtk4::Widget>() || picked.is_ancestor(&button),
            "picked {picked:?}, not the reset item"
        );

        let mut config = app.config();
        config.appearance.size_hint = false;
        app.set_config_for_test(config);
        assert!(
            pump_until(Duration::from_secs(5), || status
                .size_hint_shown()
                .is_none()),
            "the hint never went"
        );
        let before = term.imp().frame.grid.get();
        term.zoom_out();
        wait_for("the zoom never changed the grid", || {
            term.imp().frame.grid.get() != before
        });
        assert_ne!(
            term.imp().frame.grid.get(),
            before,
            "the zoom kept the grid"
        );
        assert_eq!(status.size_hint_shown(), None, "shown while switched off");

        let window = term
            .root()
            .and_then(|root| root.dynamic_cast::<crate::window::Window>().ok())
            .expect("the pane's window");
        let (layer, _) = window.toast_layer_and_overview();
        let titled = |title: &str| -> Vec<crate::toast::ToastWidget> {
            layer
                .live()
                .into_iter()
                .filter(|t| t.texts().iter().any(|text| text == title))
                .collect()
        };
        let copy_toasts = || titled(crate::notifications::COPY_TOAST_TITLE);
        // With in-window toasts preferred and another window active, the
        // pane's notification toasts in its own window.
        let mut config = app.config();
        config.notifications.routing = tililix_core::notify::Routing::PreferInWindow;
        app.set_config_for_test(config);
        crate::notifications::force_only_active(tililix_core::WindowId(uuid::Uuid::new_v4()));
        crate::notifications::on_desktop_notification(&app, pane, "build", "done");
        wait_for("the notification never toasted", || {
            !titled("build").is_empty()
        });
        let pending = titled("build").pop().expect("the notification toast");
        let copy = || {
            term.imp().set_selection((0, 0), (0, 4));
            term.activate_action("terminal.copy", None)
                .expect("the copy action");
        };
        term.process_output(b"hello");
        assert!(
            pump_until(Duration::from_secs(5), || {
                copy();
                !copy_toasts().is_empty()
            }),
            "no copy confirmed"
        );
        let first = copy_toasts().pop().expect("the copy toast");
        let texts = first.texts();
        assert_eq!(texts.len(), 1, "the title alone: {texts:?}");
        assert!(first.origin_label().is_none(), "no origin line");
        copy();
        wait_for("the second copy never replaced the toast", || {
            let shown = copy_toasts();
            shown.len() == 1 && !shown[0].is(&first) && !first.is_live()
        });
        let shown = copy_toasts();
        assert_eq!(shown.len(), 1, "two copies, one toast");
        assert!(!shown[0].is(&first) && !first.is_live(), "popped again");
        assert!(pending.is_live(), "a copy keeps the pane's notification");
        crate::notifications::force_window_active(None);
    }
}

/// The bounded draw lock in a real window.
mod draw_lock_tests {
    use super::visibility_tests::{focused_pane, seeded_app, shows, split, terminal};
    use super::*;
    use tililix_term::hold::HOLD_TIMEOUT;
    use tililix_term::shared::{LockMode, DRAW_LOCK_BUDGET};

    /// Another thread holds the terminal while a held frame draws: the draw skips without
    /// touching the hold's deadline timer or the painted count, shows the kept texture, and the
    /// re-requested draw blocks until the lock is free. A skip at the hold's deadline is
    /// re-requested directly, and its blocking retry ends the hold. Only the order of lock uses
    /// is asserted; every bound is a generous timeout, not a timing window.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh draw_skip_keeps_hold_timer"]
    fn draw_skip_keeps_hold_timer() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let imp = term.imp();
        // Inactive window: no cursor blink, so only the draws this test causes run.
        imp.force_toplevel_for_test(Some(false), None);
        await_frame(&term);
        let surface = imp.surface.borrow().clone().expect("a pane surface");

        term.process_output(b"\x1b[?2026h\r\nheld-text");
        imp.queue_draw_for_test();
        assert!(
            pump_until(Duration::from_secs(2), || imp
                .frame
                .hold_deadline
                .borrow()
                .is_some()),
            "the held draw armed no deadline timer"
        );
        let painted = imp.frame.painted_fed.get();
        let reused = presenter_counters(&surface).reused;
        imp.frame.lock_uses.borrow_mut().clear();
        let holder = imp.hold_lock_elsewhere_for_test();
        imp.queue_draw_for_test();
        assert!(
            pump_until(Duration::from_secs(5), || !imp
                .frame
                .lock_uses
                .borrow()
                .is_empty()),
            "{:?}",
            imp.frame.lock_uses.borrow()
        );
        assert_eq!(
            imp.frame.lock_uses.borrow()[..],
            ["no-lock:held"],
            "a held draw tries no lock, so the lock held elsewhere does not matter"
        );
        assert!(
            !holder.released(),
            "the held draw waited for the other thread's lock"
        );
        assert!(
            imp.frame.hold_deadline.borrow().is_some(),
            "the held draw removed the deadline timer"
        );
        assert_eq!(
            imp.frame.painted_fed.get(),
            painted,
            "a held draw counted output as painted"
        );
        assert!(
            presenter_counters(&surface).reused > reused,
            "the held draw did not show the kept texture"
        );
        assert_eq!(
            imp.frame.lock_policy.get().mode(true),
            LockMode::Try(DRAW_LOCK_BUDGET),
            "a held draw changed the lock policy"
        );
        drop(holder);

        term.process_output(b"\x1b[?2026l");
        assert!(pump_until(Duration::from_secs(2), || !imp.hold_active_for_test()));
        // No draw ran since the first hold ended, so its deadline timer is still armed: wait
        // for the new hold's own held draw, which replaces that stale timer with its own.
        imp.frame.lock_uses.borrow_mut().clear();
        term.process_output(b"\x1b[?2026h\r\ndeadline-text");
        imp.queue_draw_for_test();
        assert!(pump_until(Duration::from_secs(2), || imp
            .frame
            .lock_uses
            .borrow()
            .iter()
            .any(|u| u.ends_with(":held"))));
        assert!(imp.frame.hold_deadline.borrow().is_some());
        imp.frame.lock_uses.borrow_mut().clear();
        // Held from now (well before the 1 s deadline) until a draw has blocked on it: no
        // output, no blink, so the deadline timer's draw is the first to try the lock.
        let holder = imp.hold_lock_elsewhere_for_test();
        assert!(
            pump_until(HOLD_TIMEOUT * 5, || !imp.hold_active_for_test()),
            "the hold outlived its deadline: {:?}",
            imp.frame.lock_uses.borrow()
        );
        assert_eq!(
            imp.frame.lock_uses.borrow()[..],
            ["try:skipped", "follow-up:direct", "block:copied"],
            "the deadline draw skipped, was re-requested directly, and its blocking retry ended the hold"
        );
        assert!(holder.released());
        drop(holder);
        assert!(shows(&term, "deadline-text"));
    }

    /// No try-locked draw comes before a pane's first copy; a resize copies the snapshot in its
    /// own lock hold, so the next draw, with the terminal held elsewhere, skips once (within its
    /// budget) and shows the new grid; the draw after it blocks. A hide frees the snapshot and
    /// the reveal draw blocks.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh draw_snapshot_after_resize"]
    fn draw_snapshot_after_resize() {
        let (app, _wid, tid) = seeded_app();
        let first = focused_pane(&app, tid);
        let term = terminal(&app, tid, first);
        let imp = term.imp();
        imp.force_toplevel_for_test(Some(false), None);
        await_frame(&term);
        let uses = imp.frame.lock_uses.borrow().clone();
        let first_copy = uses
            .iter()
            .position(|u| matches!(*u, "resize-copy" | "block:copied"))
            .unwrap_or_else(|| panic!("no copy yet: {uses:?}"));
        assert!(
            uses[..first_copy].iter().all(|u| !u.starts_with("try:")),
            "a try-locked draw before any copy: {uses:?}"
        );

        let before = imp.frame.grid.get().expect("a sized grid");
        imp.frame.lock_uses.borrow_mut().clear();
        split(&app, tid, first);
        imp.force_toplevel_for_test(Some(false), None);
        let after = imp.frame.grid.get().expect("a sized grid");
        assert_ne!(
            (after.rows, after.cols),
            (before.rows, before.cols),
            "the split resized nothing"
        );
        assert!(
            imp.frame.lock_uses.borrow().contains(&"resize-copy"),
            "{:?}",
            imp.frame.lock_uses.borrow()
        );
        {
            let snap = imp.snapshot();
            assert_eq!((snap.rows(), snap.cols()), (after.rows, after.cols));
        }
        assert!(imp.frame.snapshot_usable.get());

        imp.frame.lock_uses.borrow_mut().clear();
        let holder = imp.hold_lock_elsewhere_for_test();
        imp.queue_draw_for_test();
        assert!(
            pump_until(Duration::from_secs(5), || imp
                .frame
                .lock_uses
                .borrow()
                .len()
                >= 3),
            "{:?}",
            imp.frame.lock_uses.borrow()
        );
        // The draw skipped (a try-lock gives up within its 500 µs budget), then blocked.
        assert_eq!(
            imp.frame.lock_uses.borrow()[..3],
            ["try:skipped", "follow-up:routed", "block:copied"]
        );
        assert!(holder.released());
        drop(holder);

        imp.force_toplevel_for_test(Some(false), Some(true));
        assert!(
            !imp.frame.snapshot_usable.get(),
            "a freed snapshot still counts as usable"
        );
        imp.frame.lock_uses.borrow_mut().clear();
        imp.force_toplevel_for_test(Some(false), None);
        assert!(pump_until(Duration::from_secs(2), || !imp
            .frame
            .lock_uses
            .borrow()
            .is_empty()));
        assert_eq!(
            imp.frame.lock_uses.borrow()[0],
            "block:copied",
            "the reveal draw did not block"
        );
    }

    /// A hidden pane whose grid changes (here a bigger font) resizes without copying: the
    /// hide's release holds, nothing counts as a usable snapshot, and the reveal draw blocks
    /// and copies the new grid.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_hidden_pane_resized_copies_on_reveal"]
    fn a_hidden_pane_resized_copies_on_reveal() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let imp = term.imp();
        imp.force_toplevel_for_test(Some(false), None);
        await_frame(&term);
        let before = imp.frame.grid.get().expect("a sized grid");

        imp.force_toplevel_for_test(Some(false), Some(true));
        imp.frame.lock_uses.borrow_mut().clear();
        let mut bigger = imp.font_request.borrow().clone();
        bigger.points *= 2.0;
        assert!(
            imp.apply_font_request(bigger),
            "the bigger font was refused"
        );
        wait_for("the font change never resized the grid", || {
            imp.frame
                .grid
                .get()
                .is_some_and(|g| (g.rows, g.cols) != (before.rows, before.cols))
        });
        let after = imp.frame.grid.get().expect("a sized grid");
        assert_ne!(
            (after.rows, after.cols),
            (before.rows, before.cols),
            "the font change resized nothing"
        );
        assert_eq!(imp.frame.lock_uses.borrow()[..], ["resize-hidden"]);
        assert!(
            !imp.frame.snapshot_usable.get(),
            "a hidden resize made the snapshot usable"
        );
        assert!(
            imp.snapshot_text().is_empty(),
            "a hidden resize refilled the freed snapshot"
        );

        imp.force_toplevel_for_test(Some(false), None);
        assert!(pump_until(Duration::from_secs(2), || imp
            .frame
            .lock_uses
            .borrow()
            .len()
            > 1));
        assert_eq!(
            imp.frame.lock_uses.borrow()[1],
            "block:copied",
            "the reveal draw did not block"
        );
        let snap = imp.snapshot();
        assert_eq!((snap.rows(), snap.cols()), (after.rows, after.cols));
    }
}

/// Draw pacing through the pane's window. Counts frame-clock ticks and
/// presenter renders, never seconds.
mod pacer_tests {
    use super::*;
    use crate::application::Application;
    use gtk4::prelude::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use tililix_core::SplitDirection;

    /// What every test pane runs: `cat` with the terminal's echo off, so typed
    /// bytes and mouse reports reach no user shell and print nothing; each
    /// test feeds the output (and the echo) it needs itself.
    fn neutral_launch() -> tililix_pty::Launch {
        let argv = ["sh", "-c", "stty -echo; exec cat"].map(std::ffi::OsString::from);
        tililix_pty::Launch::command(&argv, std::path::Path::new("/")).expect("sh is on PATH")
    }

    /// One window, one tab split in two, both panes running
    /// [`neutral_launch`]. The window is forced active and the keyboard
    /// pinned on the first pane, so `focused()` holds for it alone whatever
    /// Xvfb's focus does. Returns the app (keep it alive), the window, the
    /// focused pane and the unfocused one.
    pub(super) fn two_panes() -> (
        Application,
        crate::window::Window,
        TerminalWidget,
        TerminalWidget,
    ) {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let app = Application::default();
        let first = crate::cli_ops::open_window(
            &app,
            Some(crate::cli_ops::NewPane {
                profile: None,
                title: None,
                launch: neutral_launch().into(),
            }),
        );
        wait_for("the first pane never drew", || first_pane_drawn(&app));
        let (wid, tid) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            (ws.windows()[0].id, ws.windows()[0].tabs[0])
        };
        let summary = app
            .workspace()
            .borrow_mut()
            .split_pane(tid, first, SplitDirection::Horizontal, None, false)
            .expect("a split");
        let (_, second) = summary.new_pane.expect("a split mints a pane");
        // `create_terminal` takes the stashed launch instead of the profile's shell.
        app.stash_launch(second, neutral_launch().into());
        crate::reconcile::apply(&app, &summary);
        await_new_pane(&app, tid, &[first]);
        let leaves = app
            .workspace()
            .borrow()
            .tab(tid)
            .expect("tab")
            .layout
            .leaves();
        let tab = app.tab_widget(tid).expect("tab widget");
        let focused = tab.terminal_for(leaves[0]).expect("first terminal");
        let unfocused = tab.terminal_for(leaves[1]).expect("second terminal");
        let _ = focused.grab_focus();
        drain_idle();
        for pane in [&focused, &unfocused] {
            pane.imp().force_toplevel_for_test(Some(true), None);
        }
        unfocused.imp().on_focus_change(false);
        focused.imp().on_focus_change(true);
        assert!(focused.is_focused_pane() && !unfocused.is_focused_pane());
        let window = app.window_widget(wid).expect("the window");
        await_frame(&focused);
        await_frame(&unfocused);
        (app, window, focused, unfocused)
    }

    /// The pane's GL surface.
    fn surface(pane: &TerminalWidget) -> crate::pane_surface::PaneSurface {
        pane.imp().surface.borrow().clone().expect("a pane surface")
    }

    /// Frames the pane's presenter rendered so far.
    pub(super) fn renders(pane: &TerminalWidget) -> u64 {
        presenter_counters(&surface(pane)).renders
    }

    /// Runs `each(k)` at frame-clock tick k of `pane`'s window until `n`
    /// ticks ran (10 s cap); returns the ticks run.
    fn on_ticks(pane: &TerminalWidget, n: u32, each: impl Fn(u32) + 'static) -> u32 {
        let seen = Rc::new(Cell::new(0u32));
        let counter = Rc::clone(&seen);
        let id = surface(pane).add_tick_callback(move |_, _| {
            let k = counter.get();
            each(k);
            counter.set(k + 1);
            glib::ControlFlow::Continue
        });
        let done = pump_until(Duration::from_secs(10), || seen.get() >= n);
        id.remove();
        assert!(done, "only {} of {n} frame-clock ticks", seen.get());
        seen.get()
    }

    /// The 30 Hz cap over `ticks` frame-clock ticks that took `elapsed` on
    /// the pacer's clock, plus 2: one render per elapsed interval, and never
    /// more than one per tick (Xvfb may tick slower than 60 Hz).
    pub(super) fn render_cap(ticks: u32, elapsed: Duration) -> u64 {
        let by_ticks = u64::from(ticks);
        let interval = tililix_term::pacing::UNFOCUSED_INTERVAL.as_micros();
        let by_time = u64::try_from(elapsed.as_micros().div_ceil(interval)).unwrap_or(u64::MAX);
        by_ticks.min(by_time) + 2
    }

    /// Whether any snapshot row contains `needle`.
    fn shows(pane: &TerminalWidget, needle: &str) -> bool {
        pane.imp()
            .snapshot_text()
            .iter()
            .any(|l| l.contains(needle))
    }

    /// An unfocused pane flooding at every tick renders at most at the 30 Hz
    /// cap (+2 ticks of slack); the focused pane flooding beside it renders at
    /// every tick (−2 ticks of slack).
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pacing_unfocused_flood"]
    fn pacing_unfocused_flood() {
        let (_app, _window, focused, unfocused) = two_panes();
        let before = (renders(&focused), renders(&unfocused));
        let started = crate::window::pacer_now();
        let (f, u) = (focused.clone(), unfocused.clone());
        let ticks = on_ticks(&focused, 120, move |k| {
            f.process_output(format!("focused {k}\r\n").as_bytes());
            u.process_output(format!("unfocused {k}\r\n").as_bytes());
        });
        let elapsed = crate::window::pacer_now() - started;
        let focused_renders = renders(&focused) - before.0;
        let paced = renders(&unfocused) - before.1;
        let cap = render_cap(ticks, elapsed);
        assert!(
            paced > 0 && paced <= cap,
            "unfocused pane: {paced} renders over {ticks} ticks, cap {cap} ({elapsed:?})"
        );
        assert!(
            focused_renders + 2 >= u64::from(ticks),
            "focused pane: {focused_renders} renders over {ticks} fed ticks ({elapsed:?})"
        );
    }

    /// A pane leaving the animating set is forgotten by the window unless its output still
    /// waits for a slow tick.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pacing_animation_stop_forgets"]
    fn pacing_animation_stop_forgets_the_pane() {
        let (_app, window, _focused, unfocused) = two_panes();
        window.pacer_set_animating(&unfocused, true);
        assert!(window.tracks_paced_pane_for_test(&unfocused));
        window.pacer_set_animating(&unfocused, false);
        assert!(
            !window.tracks_paced_pane_for_test(&unfocused),
            "neither deferred nor animating, still remembered"
        );

        window.route_output(&unfocused);
        assert_eq!(
            window.route_output(&unfocused),
            tililix_term::pacing::Route::Deferred,
            "a second output within the interval waits"
        );
        window.pacer_set_animating(&unfocused, true);
        window.pacer_set_animating(&unfocused, false);
        assert!(
            window.tracks_paced_pane_for_test(&unfocused),
            "its deferred output still needs the pane"
        );
    }

    /// Once a flood stops, its last output is drawn and the window's slow tick
    /// goes away: an idle window has no tick callback.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pacing_tick_removed"]
    fn pacing_tick_removed() {
        let (_app, window, _focused, unfocused) = two_panes();
        let u = unfocused.clone();
        on_ticks(&unfocused, 30, move |k| {
            u.process_output(format!("burst {k}\r\n").as_bytes());
        });
        wait_for("the flood's last output never drew", || {
            shows(&unfocused, "burst 29") && !window.pacer_tick_installed()
        });
        assert!(
            window.pacer_tick_counts().0 > 0,
            "the flood was never paced"
        );
        assert!(
            shows(&unfocused, "burst 29"),
            "the last deferred output was drawn"
        );
        assert!(
            !window.pacer_tick_installed(),
            "the slow tick outlived the flood"
        );
        let (ticks, _) = window.pacer_tick_counts();
        // A frame-count wait: no slow tick may run in these frames.
        wait_frames(&unfocused, 6);
        assert_eq!(
            window.pacer_tick_counts().0,
            ticks,
            "the slow tick still runs"
        );
    }

    /// An animating unfocused pane is asked for a frame at every slow tick
    /// (at most 30 times a second), and the tick goes once it stops.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pacing_animating_pane_draws_at_the_slow_tick"]
    fn pacing_animating_pane_draws_at_the_slow_tick() {
        let (_app, window, focused, unfocused) = two_panes();
        window.pacer_set_animating(&unfocused, true);
        let refreshes = unfocused.imp().refresh_count();
        let started = crate::window::pacer_now();
        let ticks = on_ticks(&focused, 60, |_| {});
        let elapsed = crate::window::pacer_now() - started;
        let draws = unfocused.imp().refresh_count() - refreshes;
        let cap = render_cap(ticks, elapsed);
        assert!(
            draws >= 10 && draws <= cap,
            "{draws} draws over {ticks} ticks, cap {cap} ({elapsed:?})"
        );
        window.pacer_set_animating(&unfocused, false);
        wait_for("the slow tick never went", || {
            !window.pacer_tick_installed()
        });
        assert!(!window.pacer_tick_installed());
    }

    /// A deferred pane that gains the keyboard leaves the pacer and draws at
    /// once: no slow tick fires for it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pacing_focus_gain_draws_a_deferred_pane"]
    fn pacing_focus_gain_draws_a_deferred_pane() {
        let (_app, window, focused, unfocused) = two_panes();
        unfocused.process_output(b"first\r\n");
        unfocused.process_output(b"deferred-line\r\n");
        assert!(
            window.pacer_tick_installed(),
            "the second write was deferred"
        );
        let (_, fires) = window.pacer_tick_counts();
        focused.imp().on_focus_change(false);
        unfocused.imp().on_focus_change(true);
        wait_for("the deferred line never drew", || {
            shows(&unfocused, "deferred-line") && !window.pacer_tick_installed()
        });
        assert!(shows(&unfocused, "deferred-line"));
        assert_eq!(
            window.pacer_tick_counts().1,
            fires,
            "a slow tick routed a pane that has the keyboard"
        );
        assert!(!window.pacer_tick_installed());
    }

    /// While the focused pane's echo is pending, the slow tick does not fire:
    /// no frame that paints an echo also renders the flooding unfocused pane.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pacing_input_first"]
    fn pacing_input_first() {
        let (_app, _window, focused, unfocused) = two_panes();
        let clock = surface(&focused).frame_clock().expect("a realized surface");
        // Per frame: (an echo was painted in it, the unfocused pane rendered in it).
        let frames: Rc<RefCell<Vec<(bool, bool)>>> = Rc::default();
        let pending = Rc::new(Cell::new(false));
        let last = Rc::new(Cell::new(renders(&unfocused)));
        let count = Rc::new(Cell::new(0u32));
        let handler = {
            let (frames, pending, last, count) =
                (frames.clone(), pending.clone(), last.clone(), count.clone());
            let (f, u) = (focused.clone(), unfocused.clone());
            clock.connect_after_paint(move |_| {
                let now_pending = f.imp().frame.echo_fed.get().is_some();
                let rendered = renders(&u);
                frames
                    .borrow_mut()
                    .push((pending.get() && !now_pending, rendered > last.get()));
                last.set(rendered);
                // Typed at the end of a frame, so the next frame's slow tick
                // sees the wait whatever order the tick callbacks run in.
                let k = count.get();
                count.set(k + 1);
                if k % 6 == 0 && !now_pending {
                    f.send_bytes(b"a");
                }
                pending.set(f.imp().frame.echo_fed.get().is_some());
            })
        };
        let (f, u) = (focused.clone(), unfocused.clone());
        let ticks = on_ticks(&focused, 120, move |k| {
            u.process_output(format!("flood {k}\r\n").as_bytes());
            // The echo, one frame after the key.
            if f.imp().frame.echo_fed.get().is_some() {
                f.process_output(b"a");
            }
        });
        clock.disconnect(handler);
        let frames = frames.borrow();
        let echoes = frames.iter().filter(|(echo, _)| *echo).count();
        let paced = frames.iter().filter(|(_, rendered)| *rendered).count();
        let shared = frames
            .iter()
            .filter(|(echo, rendered)| *echo && *rendered)
            .count();
        assert!(
            echoes >= 10,
            "only {echoes} echoes painted over {ticks} ticks"
        );
        assert!(paced > 0, "the unfocused pane stopped rendering");
        assert_eq!(
            shared, 0,
            "{shared} of {echoes} echo frames also rendered the paced pane"
        );
    }

    /// Mouse reports written to an unfocused mouse-tracking pane start no
    /// echo wait: slow ticks keep firing and its redraws stay paced.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh pacing_unfocused_mouse_report"]
    fn pacing_unfocused_mouse_report() {
        let (_app, window, _focused, unfocused) = two_panes();
        unfocused.process_output(b"\x1b[?1003h\x1b[?1006h");
        await_frame(&unfocused);
        let before = renders(&unfocused);
        let (_, fires_before) = window.pacer_tick_counts();
        let waited = Rc::new(Cell::new(false));
        let (u, w) = (unfocused.clone(), waited.clone());
        let started = crate::window::pacer_now();
        let ticks = on_ticks(&unfocused, 120, move |k| {
            // What the pointer controller writes on motion, then the program's redraw.
            u.send_bytes(b"\x1b[<35;10;5M");
            u.process_output(format!("redraw {k}\r\n").as_bytes());
            w.set(w.get() || u.imp().frame.echo_fed.get().is_some());
        });
        let elapsed = crate::window::pacer_now() - started;
        let fires = window.pacer_tick_counts().1 - fires_before;
        let paced = renders(&unfocused) - before;
        let cap = render_cap(ticks, elapsed);
        assert!(
            !waited.get(),
            "a report to an unfocused pane started an echo wait"
        );
        assert!(
            fires * 3 + 6 >= u64::from(ticks),
            "{fires} slow ticks fired over {ticks} ticks"
        );
        assert!(
            paced > 0 && paced <= cap,
            "{paced} renders over {ticks} ticks, cap {cap} ({elapsed:?})"
        );
    }

    /// Output during a mode-2026 hold asks for no draw: the hold's end or its
    /// deadline draws, and the deadline timer is armed by the wake.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh hold_no_draw_while_held"]
    fn hold_no_draw_while_held() {
        let (_app, _window, _focused, unfocused) = two_panes();
        unfocused.process_output(b"\x1b[?2026h");
        assert!(unfocused.imp().hold_active_for_test());
        let asked = unfocused.imp().frame.wake_draws.get();
        for i in 0..20 {
            unfocused.process_output(format!("held {i}\r\n").as_bytes());
        }
        wait_for("no deadline timer while held", || {
            unfocused.imp().frame.hold_deadline.borrow().is_some()
        });
        // A frame-count wait: no wake may ask for a draw in these frames.
        wait_frames(&unfocused, 5);
        assert_eq!(
            unfocused.imp().frame.wake_draws.get(),
            asked,
            "a wake asked for a draw during the hold"
        );
        assert!(
            unfocused.imp().frame.hold_deadline.borrow().is_some(),
            "no deadline timer while held"
        );
        wait_for("the deadline never ended the hold", || {
            !unfocused.imp().hold_active_for_test() && shows(&unfocused, "held 19")
        });
        assert!(
            !unfocused.imp().hold_active_for_test(),
            "the deadline ended the hold"
        );
        assert!(shows(&unfocused, "held 19"));
    }
}

/// Custom-shader display tests on real panes. Run each via `scripts/gtk-test.sh <name>`.
mod shader_tests {
    use super::*;
    use crate::application::Application;
    use crate::presenter::test_support::corpus_path;
    use gtk4::prelude::*;
    use tililix_core::{Config, PaneId, ShaderAnimation, ShaderPath, TabId};

    /// Default profile `name` runs the corpus `shaders` with `animation`; "plain" runs none.
    /// Both run `cat` on the same scheme.
    fn shader_config(name: &str, shaders: &[&str], animation: ShaderAnimation) -> Config {
        let paths: Vec<std::path::PathBuf> = shaders.iter().copied().map(corpus_path).collect();
        shader_config_with_paths(name, &paths, animation)
    }

    /// `shader_config` with the shader files given by path.
    pub(super) fn shader_config_with_paths(
        name: &str,
        paths: &[std::path::PathBuf],
        animation: ShaderAnimation,
    ) -> Config {
        let quiet = tililix_core::Profile {
            shell: "cat".into(),
            ..tililix_core::Profile::default()
        };
        let mut config = Config {
            default_profile: name.to_owned(),
            ..Config::default()
        };
        config.profiles.insert(
            name.to_owned(),
            tililix_core::Profile {
                custom_shaders: paths
                    .iter()
                    .map(|path| ShaderPath {
                        raw: path.display().to_string(),
                        optional: false,
                    })
                    .collect(),
                custom_shader_animation: animation,
                ..quiet.clone()
            },
        );
        config.profiles.insert("plain".into(), quiet);
        config
    }

    /// An app on `config`, seeded as startup seeds it, with one window; returns its first tab.
    pub(super) fn shader_app(config: Config) -> (Application, TabId) {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        crate::toast::set_lifetime_for_test(Duration::from_secs(120));
        let app = Application::default();
        app.set_config_for_test(config.clone());
        crate::shaders::registry().on_config_replaced(None, &config);
        crate::cli_ops::open_window(&app, None);
        wait_for("the first pane never drew", || first_pane_drawn(&app));
        let tid = app.workspace().borrow().windows()[0].tabs[0];
        (app, tid)
    }

    /// The tab's focused pane.
    pub(super) fn focused(app: &Application, tid: TabId) -> PaneId {
        app.workspace()
            .borrow()
            .tab(tid)
            .expect("tab")
            .layout
            .focused()
    }

    /// The widget of `pane` in `tid`.
    pub(super) fn pane(app: &Application, tid: TabId, pane: PaneId) -> TerminalWidget {
        app.tab_widget(tid)
            .expect("tab widget")
            .terminal_for(pane)
            .expect("terminal")
    }

    /// The pane's surface, which owns its presenter.
    pub(super) fn surface(term: &TerminalWidget) -> crate::pane_surface::PaneSurface {
        term.imp().surface.borrow().clone().expect("a pane surface")
    }

    /// The last frame went through a linked chain.
    fn shaded(term: &TerminalWidget) -> bool {
        term.last_frame_params().is_some_and(|p| p.shader.is_some())
    }

    /// Waits until the pane's frames are shaded (20 s cap). Draws nothing itself: a linked
    /// chain must redraw its panes, and a forced draw here would hide a lost redraw.
    pub(super) fn until_shaded(term: &TerminalWidget) -> bool {
        pump_until(Duration::from_secs(20), || shaded(term))
    }

    /// `term`'s running stack, as the next frame draws it.
    fn stack(term: &TerminalWidget) -> Vec<tililix_render::types::StackEntry> {
        crate::shaders::registry().stack_for_frame(term)
    }

    /// Splits `tid`'s focused pane; returns (focused, new).
    fn split(app: &Application, tid: TabId) -> (PaneId, PaneId) {
        let first = focused(app, tid);
        let summary = app
            .workspace()
            .borrow_mut()
            .split_pane(
                tid,
                first,
                tililix_core::SplitDirection::Horizontal,
                None,
                false,
            )
            .expect("a split");
        crate::reconcile::apply(app, &summary);
        await_new_pane(app, tid, &[first]);
        let leaves = app
            .workspace()
            .borrow()
            .tab(tid)
            .expect("tab")
            .layout
            .leaves();
        let second = *leaves.iter().find(|p| **p != first).expect("a second pane");
        (first, second)
    }

    /// A fresh `XDG_CONFIG_HOME`, so config saves never touch the developer's file.
    fn scratch_config_home(name: &str) -> std::path::PathBuf {
        let home =
            std::env::temp_dir().join(format!("tililix-shader-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        home
    }

    /// A quiet pane whose animation is off renders through its chain once, then nothing over
    /// 120 ticks of requested paints.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_idle_no_renders"]
    fn shader_idle_no_renders() {
        let (app, tid) = shader_app(shader_config("fx", &["crt.glsl"], ShaderAnimation::Off));
        let term = pane(&app, tid, focused(&app, tid));
        // An inactive window: no cursor blink.
        term.imp().force_toplevel_for_test(Some(false), Some(false));
        assert!(until_shaded(&term), "the chain linked");
        let surfaces = [surface(&term)];
        await_title_settled(&term);
        paint_for_ticks(&surfaces, 10);
        let before = presenter_counters(&surfaces[0]);
        paint_for_ticks(&surfaces, 120);
        let after = presenter_counters(&surfaces[0]);
        assert!(before.shader_renders > 0, "drawn through the chain");
        assert_eq!(
            after.renders, before.renders,
            "an idle shader pane rendered"
        );
        assert!(after.reused > before.reused, "the surface asked for frames");
    }

    /// Switching to a shader profile on the same scheme shades the pane; switching back frees
    /// its slot; pane time keeps running across switches.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_profile_switch"]
    fn shader_profile_switch() {
        let mut config = shader_config("fx", &["crt.glsl"], ShaderAnimation::Off);
        config.default_profile = "plain".into();
        let (app, tid) = shader_app(config);
        let id = focused(&app, tid);
        let term = pane(&app, tid, id);
        let tab = app.tab_widget(tid).expect("tab widget");
        assert!(!shaded(&term), "plain has no shaders");

        tab.switch_pane_profile(id, "fx");
        assert!(until_shaded(&term), "same scheme, still switched");
        let first = term
            .last_frame_params()
            .and_then(|p| p.shader)
            .expect("a shader frame")
            .frame_time;
        assert_eq!(stack(&term).len(), 1);

        tab.switch_pane_profile(id, "plain");
        assert!(pump_until(Duration::from_secs(5), || {
            term.imp().queue_draw_for_test();
            !shaded(&term)
        }));
        assert!(
            crate::shaders::registry().slots_for_test(&term).is_empty(),
            "the plain list frees the slot"
        );

        await_frame(&term);
        tab.switch_pane_profile(id, "fx");
        assert!(until_shaded(&term), "requested again from the kept read");
        let later = term
            .last_frame_params()
            .and_then(|p| p.shader)
            .expect("a shader frame")
            .frame_time;
        assert!(
            later > first,
            "pane time continues: {first:?} then {later:?}"
        );
    }

    /// A shader held in `Compiling` leaves the pane drawing unshaded: every change renders at
    /// once and no frame waits; releasing the hold shades it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_compile_never_blocks"]
    fn shader_compile_never_blocks() {
        let registry = crate::shaders::registry();
        registry.hold_new_shaders_for_test(true);
        let (app, tid) = shader_app(shader_config("fx", &["crt.glsl"], ShaderAnimation::Off));
        let term = pane(&app, tid, focused(&app, tid));
        term.imp().force_toplevel_for_test(Some(false), Some(false));
        let held = || -> Vec<tililix_render::shader::library::ShaderId> {
            registry
                .slots_for_test(&term)
                .iter()
                .filter_map(|(_, shader, _)| *shader)
                .collect()
        };
        assert!(pump_until(Duration::from_secs(10), || !held().is_empty()));
        let app_gl = crate::gl_context::app_gl().expect("GL");
        assert!(app_gl.shaders().is_compiling(), "held in Compiling");
        {
            use crate::preferences::shaders::{FileStatus, ShaderStatusSource};
            assert_eq!(
                registry.files("fx"),
                vec![FileStatus::Pending],
                "a held, compiling shader reads as pending in the editor"
            );
        }

        let surface = surface(&term);
        let started = Instant::now();
        for n in 1..=5 {
            let before = presenter_counters(&surface).renders;
            term.imp().set_selection((0, 0), (0, n));
            term.imp().queue_draw_for_test();
            assert!(
                pump_until(Duration::from_secs(5), || presenter_counters(&surface)
                    .renders
                    > before),
                "frame {n} rendered while compiling"
            );
            assert!(!shaded(&term), "unshaded while compiling");
        }
        assert!(started.elapsed() < Duration::from_secs(10), "frames waited");
        assert_eq!(presenter_counters(&surface).shader_renders, 0);

        for shader in held() {
            app_gl.shaders().hold_compiling(shader, false);
        }
        registry.hold_new_shaders_for_test(false);
        assert!(until_shaded(&term), "linked once released");
    }

    /// A `Focused` pane switched to a plain profile and back gets a fresh slot: once its shader links,
    /// the pane animates and draws shaded on its own, without any output or forced draw.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_relinked_stack_animates"]
    fn shader_relinked_stack_animates() {
        let (app, tid) = shader_app(shader_config(
            "fx",
            &["uniform_probe.glsl"],
            ShaderAnimation::Focused,
        ));
        let id = focused(&app, tid);
        let term = pane(&app, tid, id);
        let tab = app.tab_widget(tid).expect("tab widget");
        term.imp().force_toplevel_for_test(Some(true), Some(false));
        term.imp().on_focus_change(true);
        assert!(until_shaded(&term), "the first chain linked");
        assert_eq!(term.imp().animation_state(), (true, false));
        let first = stack(&term)[0].slot;

        tab.switch_pane_profile(id, "plain");
        assert!(
            pump_until(Duration::from_secs(5), || !shaded(&term)),
            "plain draws unshaded"
        );
        assert_eq!(term.imp().animation_state(), (false, false));
        assert!(crate::shaders::registry().slots_for_test(&term).is_empty());

        tab.switch_pane_profile(id, "fx");
        assert!(
            pump_until(Duration::from_secs(20), || {
                term.imp().animation_state() == (true, false) && shaded(&term)
            }),
            "the new stack never restarted the pane: animation {:?}, shaded {}",
            term.imp().animation_state(),
            shaded(&term)
        );
        assert_ne!(stack(&term)[0].slot, first, "a fresh slot");
        use crate::preferences::shaders::{FileStatus, ShaderStatusSource};
        assert_eq!(
            crate::shaders::registry().files("fx"),
            vec![FileStatus::Ready],
            "the editor reads the shader as ready"
        );
    }

    /// A settled, focused pane that takes a program another pane already linked (a new tab or
    /// a switch to a profile in use) animates and draws shaded on its own: that program never
    /// moves from compiling to linked for it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_shared_program_animates"]
    fn shader_shared_program_animates() {
        let (app, tid) = shader_app(shader_config(
            "fx",
            &["uniform_probe.glsl"],
            ShaderAnimation::Focused,
        ));
        let term = pane(&app, tid, focused(&app, tid));
        assert!(until_shaded(&term), "the first pane linked");
        let (_, second) = split(&app, tid);
        let tab = app.tab_widget(tid).expect("tab widget");
        let other = pane(&app, tid, second);
        tab.switch_pane_profile(second, "plain");
        other.imp().force_toplevel_for_test(Some(true), Some(false));
        other.imp().on_focus_change(true);
        assert!(
            pump_until(Duration::from_secs(5), || !shaded(&other)),
            "plain draws unshaded"
        );
        await_frame(&other);

        tab.switch_pane_profile(second, "fx");
        assert!(
            pump_until(Duration::from_secs(20), || {
                other.imp().animation_state() == (true, false) && shaded(&other)
            }),
            "the pane never animated: animation {:?}, shaded {}",
            other.imp().animation_state(),
            shaded(&other)
        );
    }

    /// Counts `n` ticks of `widget`'s frame clock, queueing nothing (10 s cap).
    fn count_ticks(widget: &impl IsA<gtk4::Widget>, n: u32) -> u32 {
        let seen = std::rc::Rc::new(std::cell::Cell::new(0u32));
        let counter = std::rc::Rc::clone(&seen);
        let id = widget.add_tick_callback(move |_, _| {
            counter.set(counter.get() + 1);
            glib::ControlFlow::Continue
        });
        let done = pump_until(Duration::from_secs(10), || seen.get() >= n);
        id.remove();
        assert!(done, "only {} of {n} frame-clock ticks", seen.get());
        seen.get()
    }

    /// A focused pane in an active window with `true` renders once per frame-clock tick.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_animation_focused_ticks"]
    fn shader_animation_focused_ticks() {
        let (app, tid) = shader_app(shader_config(
            "fx",
            &["uniform_probe.glsl"],
            ShaderAnimation::Focused,
        ));
        let term = pane(&app, tid, focused(&app, tid));
        term.imp().force_toplevel_for_test(Some(true), Some(false));
        term.imp().on_focus_change(true);
        assert!(until_shaded(&term));
        assert_eq!(
            term.imp().animation_state(),
            (true, false),
            "the surface tick"
        );
        let surface = surface(&term);
        let before = presenter_counters(&surface).shader_renders;
        let ticks = count_ticks(&surface, 120);
        let renders = presenter_counters(&surface).shader_renders - before;
        assert!(
            renders + 2 >= u64::from(ticks) && renders <= u64::from(ticks) + 2,
            "{renders} shader renders over {ticks} ticks"
        );
    }

    /// Backdrop and a suspended toplevel stop the animation; an active window starts it again.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_animation_backdrop_stops"]
    fn shader_animation_backdrop_stops() {
        let (app, tid) = shader_app(shader_config(
            "fx",
            &["uniform_probe.glsl"],
            ShaderAnimation::Always,
        ));
        let term = pane(&app, tid, focused(&app, tid));
        term.imp().force_toplevel_for_test(Some(true), Some(false));
        term.imp().on_focus_change(true);
        assert!(until_shaded(&term));
        assert_eq!(term.imp().animation_state(), (true, false));
        let surface = surface(&term);
        await_title_settled(&term);

        term.imp().force_toplevel_for_test(Some(false), Some(false));
        assert_eq!(term.imp().animation_state(), (false, false), "backdrop");
        await_frame(&term);
        let before = presenter_counters(&surface).renders;
        count_ticks(&surface, 120);
        assert_eq!(
            presenter_counters(&surface).renders,
            before,
            "backdrop rendered"
        );

        term.imp().force_toplevel_for_test(Some(true), Some(true));
        assert_eq!(term.imp().animation_state(), (false, false), "suspended");

        term.imp().force_toplevel_for_test(Some(true), Some(false));
        assert_eq!(term.imp().animation_state(), (true, false), "active again");
        let before = presenter_counters(&surface).renders;
        count_ticks(&surface, 30);
        assert!(
            presenter_counters(&surface).renders > before,
            "animating again"
        );
    }

    /// One tab split in two on profile "fx" (`uniform_probe.glsl`, `animation`) in an active
    /// window: the first pane focused, the second not, both shaded, the layout measured and no
    /// burst left on the second. Returns the app (keep it alive), the window, the focused pane
    /// and the unfocused one.
    fn two_shader_panes(
        animation: ShaderAnimation,
    ) -> (
        Application,
        crate::window::Window,
        TerminalWidget,
        TerminalWidget,
    ) {
        two_shader_panes_on(shader_config("fx", &["uniform_probe.glsl"], animation))
    }

    /// `two_shader_panes` on `config`, whose default profile is "fx".
    pub(super) fn two_shader_panes_on(
        config: Config,
    ) -> (
        Application,
        crate::window::Window,
        TerminalWidget,
        TerminalWidget,
    ) {
        let (app, tid) = shader_app(config);
        let first = focused(&app, tid);
        let summary = app
            .workspace()
            .borrow_mut()
            .split_pane(
                tid,
                first,
                tililix_core::SplitDirection::Horizontal,
                None,
                false,
            )
            .expect("a split");
        crate::reconcile::apply(&app, &summary);
        await_new_pane(&app, tid, &[first]);
        let leaves = app
            .workspace()
            .borrow()
            .tab(tid)
            .expect("tab")
            .layout
            .leaves();
        let second = *leaves.iter().find(|p| **p != first).expect("a second pane");
        let (a, b) = (pane(&app, tid, first), pane(&app, tid, second));
        let tab = app.tab_widget(tid).expect("tab widget");
        assert!(until_shaded(&a) && until_shaded(&b));
        assert!(
            pump_until(Duration::from_secs(5), || !tab
                .shader_layout_queued_for_test()),
            "the layout measured"
        );
        for term in [&a, &b] {
            term.imp().force_toplevel_for_test(Some(true), Some(false));
        }
        a.imp().on_focus_change(true);
        b.imp().on_focus_change(false);
        // A wake during setup (a focus change, a layout) may have started a burst on b.
        assert!(
            pump_until(crate::shaders::BURST + Duration::from_millis(500), || b
                .imp()
                .frame
                .burst
                .borrow()
                .is_none()),
            "b's setup burst ends"
        );
        let window = b
            .root()
            .and_then(|root| root.dynamic_cast::<crate::window::Window>().ok())
            .expect("a window");
        (app, window, a, b)
    }

    /// Runs `body` while counting `window`'s frame-clock ticks; returns (ticks, elapsed on the
    /// pacer's clock).
    fn ticks_during(window: &crate::window::Window, body: impl FnOnce()) -> (u32, Duration) {
        let seen = std::rc::Rc::new(std::cell::Cell::new(0u32));
        let counter = std::rc::Rc::clone(&seen);
        let id = window.add_tick_callback(move |_, _| {
            counter.set(counter.get() + 1);
            glib::ControlFlow::Continue
        });
        let started = crate::window::pacer_now();
        body();
        let elapsed = crate::window::pacer_now() - started;
        id.remove();
        (seen.get(), elapsed)
    }

    /// The longest run of skipped draws in `uses` with no lock acquisition between them (the
    /// re-requests in between do not count).
    fn longest_skip_run(uses: &[&str]) -> usize {
        let mut run = 0;
        let mut longest = 0;
        for used in uses {
            if *used == "try:skipped" {
                run += 1;
                longest = longest.max(run);
            } else if !used.starts_with("follow-up:") {
                run = 0;
            }
        }
        longest
    }

    /// With its terminal held by another thread, the focused animating pane skips at most one
    /// draw in a row, keeps rendering shaded frames (the skipped one on its kept snapshot) and
    /// its next draw blocks; the unfocused `always` pane beside it stays within the 30 Hz cap.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_lock_skip_while_animating"]
    fn shader_lock_skip_while_animating() {
        let (_app, window, a, b) = two_shader_panes(ShaderAnimation::Always);
        assert_eq!(a.imp().animation_state(), (true, false));
        assert_eq!(b.imp().animation_state(), (false, true));
        let (a_surface, b_surface) = (surface(&a), surface(&b));
        let b_before = presenter_counters(&b_surface).renders;
        let mut skips = 0;
        let (ticks, elapsed) = ticks_during(&window, || {
            for round in 0..5 {
                let rendered = presenter_counters(&a_surface).shader_renders;
                a.imp().frame.lock_uses.borrow_mut().clear();
                let holder = a.imp().hold_lock_elsewhere_for_test();
                assert!(
                    pump_until(Duration::from_secs(5), || holder.released()),
                    "round {round}: no draw blocked on the held terminal"
                );
                drop(holder);
                assert!(
                    pump_until(Duration::from_secs(2), || {
                        presenter_counters(&a_surface).shader_renders > rendered
                    }),
                    "round {round}: no shaded frame"
                );
                let uses = a.imp().frame.lock_uses.borrow().clone();
                assert!(longest_skip_run(&uses) <= 1, "round {round}: {uses:?}");
                skips += uses.iter().filter(|u| **u == "try:skipped").count();
            }
        });
        assert!(
            skips > 0,
            "no draw ever skipped: the lock was never contended"
        );
        let renders = presenter_counters(&b_surface).renders - b_before;
        let cap = super::pacer_tests::render_cap(ticks, elapsed);
        assert!(
            renders > 0 && renders <= cap,
            "unfocused pane: {renders} renders over {ticks} ticks and {elapsed:?} (cap {cap})"
        );
    }

    /// A mode-2026 hold that never ends, on an unfocused `always` pane: its slow-tick frames
    /// end the hold at the deadline, and it animates within the 30 Hz cap during and after it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_hold_deadline_while_animating"]
    fn shader_hold_deadline_while_animating() {
        use tililix_term::hold::HOLD_TIMEOUT;
        let (_app, window, _a, b) = two_shader_panes(ShaderAnimation::Always);
        assert_eq!(b.imp().animation_state(), (false, true));
        let surface = surface(&b);
        b.process_output(b"\x1b[?2026h\r\nheld");
        assert!(b.imp().hold_active_for_test());
        let before = presenter_counters(&surface).renders;
        let mut ended = false;
        let (ticks, elapsed) = ticks_during(&window, || {
            ended = pump_until(HOLD_TIMEOUT * 3, || !b.imp().hold_active_for_test());
        });
        assert!(ended, "the hold outlived its deadline");
        let renders = presenter_counters(&surface).renders - before;
        let cap = super::pacer_tests::render_cap(ticks, elapsed);
        assert!(
            renders > 0 && renders <= cap,
            "during the hold: {renders} renders over {ticks} ticks and {elapsed:?} (cap {cap})"
        );
        assert!(
            super::visibility_tests::shows(&b, "held"),
            "the held output was drawn at the deadline"
        );

        assert_eq!(
            b.imp().animation_state(),
            (false, true),
            "still on the slow tick"
        );
        let before = presenter_counters(&surface).renders;
        let (ticks, elapsed) = ticks_during(&window, || {
            count_ticks(&window, 60);
        });
        let renders = presenter_counters(&surface).renders - before;
        let cap = super::pacer_tests::render_cap(ticks, elapsed);
        assert!(
            renders > 0 && renders <= cap,
            "after the hold: {renders} renders over {ticks} ticks and {elapsed:?} (cap {cap})"
        );
    }

    /// An unfocused `always` pane renders on the window's slow tick: some frames, at most
    /// min(ticks, ⌈elapsed / UNFOCUSED_INTERVAL⌉) + 2 over 120 ticks.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_always_unfocused_is_paced"]
    fn shader_always_unfocused_is_paced() {
        let (_app, window, a, b) = two_shader_panes(ShaderAnimation::Always);
        assert_eq!(a.imp().animation_state(), (true, false));
        assert_eq!(b.imp().animation_state(), (false, true), "on the slow tick");
        let surface = surface(&b);
        let before = presenter_counters(&surface).renders;
        let started = crate::window::pacer_now();
        let ticks = count_ticks(&window, 120);
        let elapsed = crate::window::pacer_now() - started;
        let renders = presenter_counters(&surface).renders - before;
        let cap = super::pacer_tests::render_cap(ticks, elapsed);
        assert!(renders > 0, "the slow tick animates it");
        assert!(
            renders <= cap,
            "{renders} renders over {ticks} ticks and {elapsed:?} (cap {cap})"
        );
    }

    /// The shader-failure toasts a window shows.
    fn notices(window: &crate::window::Window) -> Vec<Vec<String>> {
        let (layer, _) = window.toast_layer_and_overview();
        layer
            .live()
            .iter()
            .map(crate::toast::ToastWidget::texts)
            .filter(|texts| texts.iter().any(|t| t == crate::shaders::NOTICE_TITLE))
            .collect()
    }

    /// Two panes in one window and one in another, same failing profile: one notice per
    /// window. A new tab and an unrelated config save add none; "Reload Shaders" one more each.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_failure_notice"]
    fn shader_failure_notice() {
        use crate::preferences::shaders::ShaderStatusSource;
        // The save below writes the config file: keep it off the developer's.
        let home =
            std::env::temp_dir().join(format!("tililix-shader-notice-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);

        let (app, tid) = shader_app(shader_config(
            "bad",
            &["error_at_line_12.glsl"],
            ShaderAnimation::Off,
        ));
        let wid_a = app.workspace().borrow().windows()[0].id;
        let first = focused(&app, tid);
        let summary = app
            .workspace()
            .borrow_mut()
            .split_pane(
                tid,
                first,
                tililix_core::SplitDirection::Horizontal,
                None,
                false,
            )
            .expect("a split");
        crate::reconcile::apply(&app, &summary);
        crate::cli_ops::open_window(&app, None);
        wait_for("the second window never opened", || {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.windows().len() == 2 && app.window_widget(ws.windows()[1].id).is_some()
        });
        let wid_b = app.workspace().borrow().windows()[1].id;
        let a = app.window_widget(wid_a).expect("window A");
        let b = app.window_widget(wid_b).expect("window B");

        assert!(pump_until(Duration::from_secs(20), || {
            notices(&a).len() == 1 && notices(&b).len() == 1
        }));
        let texts = notices(&a).remove(0);
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("error_at_line_12.glsl:12:")),
            "{texts:?}"
        );

        let created = app
            .workspace()
            .borrow_mut()
            .new_tab_in_window(wid_a, 1, None)
            .expect("a new tab");
        crate::reconcile::apply(&app, &created);
        let mut edited = app.config();
        edited.profiles.get_mut("plain").expect("plain").font_size = 13.0;
        app.apply_and_persist_config(edited);
        // A frame-count wait: no further notice may come after the edit.
        wait_frames(&a, 30);
        assert_eq!(
            (notices(&a).len(), notices(&b).len()),
            (1, 1),
            "no new notice"
        );

        crate::shaders::registry().reload("bad");
        assert!(
            pump_until(Duration::from_secs(20), || {
                notices(&a).len() == 2 && notices(&b).len() == 2
            }),
            "Reload Shaders notifies again: {} and {}",
            notices(&a).len(),
            notices(&b).len()
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Two profiles list one failing file, a pane on each. Once the file is fixed, "Reload
    /// Shaders" on one profile shades its pane; the other keeps its failure until reloaded.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_reload_after_a_fix"]
    fn shader_reload_after_a_fix_shades_the_pane() {
        use crate::preferences::shaders::{FileStatus, ShaderStatusSource};
        let dir =
            std::env::temp_dir().join(format!("tililix-shader-reload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let file = dir.join("shared.glsl");
        std::fs::copy(corpus_path("error_at_line_12.glsl"), &file).expect("broken shader");
        let mut config = shader_config("a", &[], ShaderAnimation::Off);
        for name in ["a", "b"] {
            config.profiles.insert(
                name.into(),
                tililix_core::Profile {
                    shell: "cat".into(),
                    custom_shaders: vec![ShaderPath {
                        raw: file.display().to_string(),
                        optional: false,
                    }],
                    ..tililix_core::Profile::default()
                },
            );
        }
        let (app, tid) = shader_app(config);
        let first = focused(&app, tid);
        let summary = app
            .workspace()
            .borrow_mut()
            .split_pane(
                tid,
                first,
                tililix_core::SplitDirection::Horizontal,
                None,
                false,
            )
            .expect("a split");
        crate::reconcile::apply(&app, &summary);
        await_new_pane(&app, tid, &[first]);
        let leaves = app
            .workspace()
            .borrow()
            .tab(tid)
            .expect("tab")
            .layout
            .leaves();
        let second = *leaves.iter().find(|p| **p != first).expect("a second pane");
        app.tab_widget(tid)
            .expect("tab widget")
            .switch_pane_profile(second, "b");
        let (a, b) = (pane(&app, tid, first), pane(&app, tid, second));
        let registry = crate::shaders::registry();
        let failed = |profile: &str| {
            matches!(
                registry.files(profile).first(),
                Some(FileStatus::Failed { .. })
            )
        };
        assert!(
            pump_until(Duration::from_secs(20), || failed("a") && failed("b")),
            "both profiles fail on the shared file"
        );

        std::fs::copy(corpus_path("uniform_probe.glsl"), &file).expect("fixed shader");
        registry.reload("a");
        assert!(until_shaded(&a), "the reloaded profile's pane is shaded");
        await_frame(&b);
        assert!(failed("b"), "the other profile is not reloaded");
        assert!(!shaded(&b), "its pane stays unshaded");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Adding a shader keeps the slot (buffers, load time) and the loaded code of the one
    /// already running; its file, edited on disk meanwhile, is not read again.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_list_edit_keeps_buffers"]
    fn shader_list_edit_keeps_buffers() {
        let home = scratch_config_home("list-edit");
        let file = home.join("probe.glsl");
        std::fs::copy(corpus_path("uniform_probe.glsl"), &file).expect("a copy");
        let mut config = shader_config("fx", &[], ShaderAnimation::Off);
        config.profiles.get_mut("fx").expect("fx").custom_shaders = vec![ShaderPath {
            raw: file.display().to_string(),
            optional: false,
        }];
        let (app, tid) = shader_app(config);
        let term = pane(&app, tid, focused(&app, tid));
        assert!(until_shaded(&term));
        let before = stack(&term);
        assert_eq!(before.len(), 1);
        std::fs::write(
            &file,
            b"#version 330\nvoid mainImage(out vec4 c, in vec2 p) {}\n",
        )
        .expect("an edit that would fail to load");
        let mut edited = app.config();
        edited
            .profiles
            .get_mut("fx")
            .expect("fx")
            .custom_shaders
            .push(ShaderPath {
                raw: corpus_path("crt.glsl").display().to_string(),
                optional: false,
            });
        app.apply_and_persist_config(edited);
        assert!(
            pump_until(Duration::from_secs(20), || stack(&term).len() == 2),
            "{:?}",
            stack(&term)
        );
        assert_eq!(stack(&term)[0], before[0], "the same slot and program");
        use crate::preferences::shaders::{FileStatus, ShaderStatusSource};
        assert_eq!(
            crate::shaders::registry().files("fx"),
            vec![FileStatus::Ready; 2],
            "the edited file was not read again"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Switching between two profiles that list the same file keeps its slot both ways.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_profile_switch_keeps_a_shared_shader"]
    fn shader_profile_switch_keeps_a_shared_shader() {
        let mut config = shader_config("fx", &["uniform_probe.glsl"], ShaderAnimation::Off);
        let mut both = config.profiles["fx"].clone();
        both.custom_shaders.push(ShaderPath {
            raw: corpus_path("crt.glsl").display().to_string(),
            optional: false,
        });
        config.profiles.insert("fx2".into(), both);
        let (app, tid) = shader_app(config);
        let id = focused(&app, tid);
        let term = pane(&app, tid, id);
        let tab = app.tab_widget(tid).expect("tab widget");
        assert!(until_shaded(&term));
        let koi = stack(&term)[0];
        tab.switch_pane_profile(id, "fx2");
        assert!(pump_until(Duration::from_secs(20), || stack(&term).len() == 2));
        assert_eq!(stack(&term)[0], koi, "the shared shader keeps its slot");
        tab.switch_pane_profile(id, "fx");
        assert!(pump_until(Duration::from_secs(20), || stack(&term).len() == 1));
        assert_eq!(stack(&term)[0], koi, "and keeps it on the way back");
    }

    /// A shader the renderer stops in one pane keeps running in the other; one notice.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_runtime_failure_skips_one_pane"]
    fn shader_runtime_failure_skips_one_pane() {
        let (_app, window, a, b) = two_shader_panes(ShaderAnimation::Off);
        let slot = stack(&a)[0].slot;
        let registry = crate::shaders::registry();
        registry.slot_failed_in_frame(slot, "GL error 0x0505".into());
        assert!(
            pump_until(Duration::from_secs(5), || stack(&a).is_empty()),
            "skipped in its pane"
        );
        assert_eq!(stack(&b).len(), 1, "the other pane keeps it");
        assert!(pump_until(Duration::from_secs(5), || notices(&window)
            .len()
            == 1));
        let texts = notices(&window).remove(0);
        assert!(
            texts.iter().any(|t| t
                == "uniform_probe.glsl: stopped in this pane after graphics errors (GL error 0x0505)"),
            "{texts:?}"
        );
        registry.slot_failed_in_frame(slot, "GL error 0x0505".into());
        // A frame-count wait: the repeated failure may post no second notice in these frames.
        wait_frames(&window, 10);
        assert_eq!(notices(&window).len(), 1, "one notice");
        a.imp().queue_draw_for_test();
        assert!(pump_until(Duration::from_secs(5), || !shaded(&a)));
        assert!(shaded(&b));
    }

    /// A shader that does not compile is skipped in every pane of the profile; the other
    /// shader of the list keeps running; one notice per window.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_compile_failure_skips_the_profile"]
    fn shader_compile_failure_skips_the_profile() {
        let (app, tid) = shader_app(shader_config(
            "bad",
            &["uniform_probe.glsl", "error_at_line_12.glsl"],
            ShaderAnimation::Off,
        ));
        let (first, second) = split(&app, tid);
        let (a, b) = (pane(&app, tid, first), pane(&app, tid, second));
        let window = a
            .root()
            .and_then(|root| root.dynamic_cast::<crate::window::Window>().ok())
            .expect("a window");
        assert!(
            pump_until(Duration::from_secs(20), || {
                stack(&a).len() == 1 && stack(&b).len() == 1 && notices(&window).len() == 1
            }),
            "stacks {:?} {:?}, notices {:?}",
            stack(&a),
            stack(&b),
            notices(&window)
        );
        assert!(
            until_shaded(&a) && until_shaded(&b),
            "the other shader keeps running"
        );
        let texts = notices(&window).remove(0);
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("error_at_line_12.glsl:12:")),
            "{texts:?}"
        );
        use crate::preferences::shaders::{FileStatus, ShaderStatusSource};
        let files = crate::shaders::registry().files("bad");
        assert_eq!(files[0], FileStatus::Ready);
        assert!(
            matches!(&files[1], FileStatus::Failed { first, .. } if first.starts_with("error_at_line_12.glsl:12:")),
            "{files:?}"
        );
        // A frame-count wait: no second notice may come in these frames.
        wait_frames(&window, 10);
        assert_eq!(notices(&window).len(), 1, "one notice per window");
    }

    /// A bell in a still, unfocused pane plays a one-second burst on the slow tick; a hidden
    /// pane gets none.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_bell_bursts_an_unfocused_pane"]
    fn shader_bell_bursts_an_unfocused_pane() {
        let (_app, _window, a, b) = two_shader_panes(ShaderAnimation::Focused);
        assert_eq!(a.imp().animation_state(), (true, false));
        assert_eq!(
            b.imp().animation_state(),
            (false, false),
            "an unfocused pane is still under When focused"
        );
        let surface = surface(&b);
        let before = presenter_counters(&surface).renders;
        b.note_shader_event(crate::shader_inputs::ShaderEvent::Bell);
        assert_eq!(
            b.imp().animation_state(),
            (false, true),
            "the burst steps it on the slow tick"
        );
        assert!(
            pump_until(Duration::from_secs(3), || b.imp().animation_state()
                == (false, false)),
            "the burst ends"
        );
        assert!(
            presenter_counters(&surface).renders > before + 1,
            "the burst drew frames"
        );
        b.imp().force_toplevel_for_test(Some(true), Some(true));
        b.note_shader_event(crate::shader_inputs::ShaderEvent::Bell);
        assert_eq!(
            b.imp().animation_state(),
            (false, false),
            "a hidden pane gets no burst"
        );
    }

    /// The shader icon marks the focused pane while a shader runs there, and follows the
    /// focus; a pane without shaders shows none.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_icon_follows_pane_focus"]
    fn shader_icon_follows_pane_focus() {
        let (app, tid) = shader_app(shader_config(
            "fx",
            &["uniform_probe.glsl"],
            ShaderAnimation::Off,
        ));
        let (first, second) = split(&app, tid);
        for id in [first, second] {
            assert!(until_shaded(&pane(&app, tid, id)));
        }
        let tab = app.tab_widget(tid).expect("tab widget");
        let icon = |id: PaneId| {
            tab.pane_status_widgets(id)
                .is_some_and(|widgets| widgets.shader_icon_shown())
        };
        let focus = |id: PaneId| {
            let summary = app
                .workspace()
                .borrow_mut()
                .focus_pane(tid, id)
                .expect("focus");
            crate::reconcile::apply(&app, &summary);
        };
        focus(first);
        assert!(
            pump_until(Duration::from_secs(5), || icon(first) && !icon(second)),
            "the focused pane shows it"
        );
        focus(second);
        assert!(
            pump_until(Duration::from_secs(5), || icon(second) && !icon(first)),
            "it follows the focus"
        );
        tab.switch_pane_profile(second, "plain");
        assert!(
            pump_until(Duration::from_secs(5), || !icon(second)),
            "no shader, no icon"
        );
    }

    /// In a `--no-shaders` session nothing is read, compiled or run; Reload does nothing.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_no_shaders_session"]
    fn shader_no_shaders_session() {
        use crate::preferences::shaders::ShaderStatusSource;
        let registry = crate::shaders::registry();
        registry.set_disabled(true);
        let (app, tid) = shader_app(shader_config(
            "fx",
            &["uniform_probe.glsl"],
            ShaderAnimation::Always,
        ));
        let term = pane(&app, tid, focused(&app, tid));
        await_frame(&term);
        assert!(term.last_frame_params().is_some(), "the pane draws");
        assert!(!shaded(&term), "no shader runs");
        assert!(registry.slots_for_test(&term).is_empty());
        assert!(registry.files("fx").is_empty(), "nothing is read");
        registry.reload("fx");
        await_frame(&term);
        assert!(!shaded(&term));
        assert_eq!(term.imp().animation_state(), (false, false));
    }

    /// Once a frame ran a shader, the fatal-loss alert names custom shaders.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_alert_mentions_no_shaders"]
    fn shader_alert_mentions_no_shaders() {
        use tililix_render::types::GlError;
        let alert = || {
            crate::gl_context::GlUnavailable::Load(GlError::ContextLost)
                .user_message(crate::gl_context::shaders_ran())
        };
        assert!(!alert().contains("--no-shaders"), "no shader ran yet");
        let (app, tid) = shader_app(shader_config(
            "fx",
            &["uniform_probe.glsl"],
            ShaderAnimation::Off,
        ));
        let term = pane(&app, tid, focused(&app, tid));
        assert!(until_shaded(&term));
        wait_for("no frame ran a shader", crate::gl_context::shaders_ran);
        assert!(
            alert().ends_with("\n\nA custom shader may have caused this. To start Tililix without shaders, run: tililix --no-shaders"),
            "{}",
            alert()
        );
    }

    /// A lone pane has no header: its shader icon shows in the corner indicator.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_icon_in_the_corner_of_a_lone_pane"]
    fn shader_icon_in_the_corner_of_a_lone_pane() {
        let (app, tid) = shader_app(shader_config(
            "fx",
            &["uniform_probe.glsl"],
            ShaderAnimation::Off,
        ));
        let id = focused(&app, tid);
        assert!(until_shaded(&pane(&app, tid, id)));
        let tab = app.tab_widget(tid).expect("tab widget");
        assert!(
            pump_until(Duration::from_secs(5), || tab
                .pane_status_widgets(id)
                .is_some_and(|widgets| widgets.shader_icon_in_corner())),
            "the corner shows the icon"
        );
    }

    /// In an inactive window (the pane lost the keyboard focus but stays its tab's focused
    /// pane), a shader ticked into the pane's profile shows the icon, and it stays.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_icon_while_the_window_is_inactive"]
    fn shader_icon_while_the_window_is_inactive() {
        let home = scratch_config_home("icon-inactive");
        let (app, tid) = shader_app(shader_config("fx", &[], ShaderAnimation::Off));
        let id = focused(&app, tid);
        let term = pane(&app, tid, id);
        let tab = app.tab_widget(tid).expect("tab widget");
        term.imp().force_toplevel_for_test(Some(false), Some(false));
        term.imp().on_focus_change(false);
        let icon = || {
            tab.pane_status_widgets(id)
                .is_some_and(|widgets| widgets.shader_icon_shown())
        };
        await_frame(&term);
        assert!(!icon(), "no shader, no icon");
        let mut ticked = app.config();
        ticked.profiles.get_mut("fx").expect("fx").custom_shaders = vec![ShaderPath {
            raw: corpus_path("uniform_probe.glsl").display().to_string(),
            optional: false,
        }];
        app.apply_and_persist_config(ticked);
        assert!(until_shaded(&term));
        assert!(
            pump_until(Duration::from_secs(5), icon),
            "the icon shows while the window is inactive"
        );
        // A frame-count wait: the icon must not go in these frames.
        wait_frames(&term, 30);
        assert!(icon(), "and stays");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A profile renamed under its pane: the pane moves to the renamed profile, which lists the
    /// same file, and keeps its slot; no frame runs unshaded in between.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_renamed_profile_keeps_the_slot"]
    fn shader_renamed_profile_keeps_the_slot() {
        let home = scratch_config_home("rename");
        let (app, tid) = shader_app(shader_config(
            "fx",
            &["uniform_probe.glsl"],
            ShaderAnimation::Off,
        ));
        let term = pane(&app, tid, focused(&app, tid));
        assert!(until_shaded(&term));
        let before = stack(&term);
        let surface = surface(&term);
        let unshaded = || {
            let counters = presenter_counters(&surface);
            counters.renders - counters.shader_renders
        };
        let plain_before = unshaded();
        let mut renamed = app.config();
        let fx = renamed.profiles.remove("fx").expect("fx");
        renamed.profiles.insert("night".into(), fx);
        renamed.default_profile = "night".into();
        app.apply_and_persist_config(renamed);
        for _ in 0..10 {
            await_frame(&term);
        }
        assert_eq!(stack(&term), before, "the same slot and program");
        assert_eq!(unshaded(), plain_before, "no unshaded frame");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A profile deleted while a pane switches to it, before its files are read: the pane
    /// keeps its running stack until it moves to its fallback, which keeps the same shader.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_deleted_profile_during_a_switch"]
    fn shader_deleted_profile_during_a_switch_keeps_the_stack() {
        let home = scratch_config_home("deleted-switch");
        let mut config = shader_config("fx", &["uniform_probe.glsl"], ShaderAnimation::Off);
        let mut other = config.profiles["fx"].clone();
        other.custom_shaders = vec![ShaderPath {
            raw: corpus_path("crt.glsl").display().to_string(),
            optional: false,
        }];
        config.profiles.insert("fx2".into(), other);
        let (app, tid) = shader_app(config);
        let id = focused(&app, tid);
        let term = pane(&app, tid, id);
        assert!(until_shaded(&term));
        let before = stack(&term);
        app.tab_widget(tid)
            .expect("tab widget")
            .switch_pane_profile(id, "fx2");
        // At once: fx2's file is still being read.
        let mut deleted = app.config();
        deleted.profiles.remove("fx2");
        app.apply_and_persist_config(deleted);
        assert_eq!(stack(&term), before, "no empty stack in between");
        for _ in 0..10 {
            await_frame(&term);
        }
        assert_eq!(stack(&term), before, "the same slot and program");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Reload Shaders, then a switch away and back before the reads are over: the pane still
    /// takes the reload (fresh slots, its skipped shader runs again).
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_reload_survives_a_switch_and_back"]
    fn shader_reload_survives_a_switch_and_back() {
        use crate::preferences::shaders::ShaderStatusSource;
        let mut config = shader_config("fx", &["uniform_probe.glsl"], ShaderAnimation::Off);
        let mut other = config.profiles["fx"].clone();
        other.custom_shaders = vec![ShaderPath {
            raw: corpus_path("crt.glsl").display().to_string(),
            optional: false,
        }];
        config.profiles.insert("fx2".into(), other);
        let (app, tid) = shader_app(config);
        let id = focused(&app, tid);
        let term = pane(&app, tid, id);
        assert!(until_shaded(&term));
        let slot = stack(&term)[0].slot;
        let registry = crate::shaders::registry();
        registry.slot_failed_in_frame(slot, "GL error 0x0505".into());
        assert!(
            pump_until(Duration::from_secs(5), || stack(&term).is_empty()),
            "skipped in its pane"
        );
        let tab = app.tab_widget(tid).expect("tab widget");
        registry.reload("fx");
        tab.switch_pane_profile(id, "fx2");
        tab.switch_pane_profile(id, "fx");
        assert!(
            pump_until(Duration::from_secs(20), || stack(&term).len() == 1),
            "the reload gave a fresh slot: {:?}",
            registry.slots_for_test(&term)
        );
        assert_ne!(stack(&term)[0].slot, slot, "a fresh slot");
    }

    /// Reload Shaders on P, then a switch to Q (whose files another pane already read, so it
    /// commits at once) and back to P before P's reads are over: P still owes its reload, so
    /// the shared shader skipped in the pane runs again on fresh slots.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_reload_survives_a_committed_detour"]
    fn shader_reload_survives_a_committed_detour() {
        use crate::preferences::shaders::ShaderStatusSource;
        let mut config = shader_config("fx", &["uniform_probe.glsl"], ShaderAnimation::Off);
        let shared = config.profiles["fx"].clone();
        config.profiles.insert("fx2".into(), shared);
        let (app, tid) = shader_app(config);
        let (first, second) = split(&app, tid);
        let tab = app.tab_widget(tid).expect("tab widget");
        tab.switch_pane_profile(second, "fx2");
        let (a, b) = (pane(&app, tid, first), pane(&app, tid, second));
        assert!(until_shaded(&a) && until_shaded(&b), "both panes run");
        let slot = stack(&a)[0].slot;
        let registry = crate::shaders::registry();
        registry.slot_failed_in_frame(slot, "GL error 0x0505".into());
        assert!(
            pump_until(Duration::from_secs(5), || stack(&a).is_empty()),
            "skipped in its pane"
        );
        registry.reload("fx");
        tab.switch_pane_profile(first, "fx2");
        assert!(
            registry
                .slots_for_test(&a)
                .iter()
                .all(|(s, _, skipped)| *s == slot && *skipped),
            "fx2 committed at once and kept the skipped shader: {:?}",
            registry.slots_for_test(&a)
        );
        tab.switch_pane_profile(first, "fx");
        assert!(
            pump_until(Duration::from_secs(20), || stack(&a).len() == 1),
            "the owed reload gave a fresh slot: {:?}",
            registry.slots_for_test(&a)
        );
        assert_ne!(stack(&a)[0].slot, slot, "a fresh slot");
    }

    /// A change of context colour wakes one shader frame; the same colours again wake nothing.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_context_change_wakes_a_frame"]
    fn shader_context_change_wakes_a_frame() {
        let (app, tid) = shader_app(shader_config(
            "fx",
            &["uniform_probe.glsl"],
            ShaderAnimation::Off,
        ));
        let term = pane(&app, tid, focused(&app, tid));
        assert!(until_shaded(&term));
        await_frame(&term);
        let before = term.shader_wake_draws_for_test();
        term.set_shader_context(Some((200, 30, 40)), None);
        assert_eq!(term.shader_wake_draws_for_test(), before + 1, "one frame");
        term.set_shader_context(Some((200, 30, 40)), None);
        assert_eq!(
            term.shader_wake_draws_for_test(),
            before + 1,
            "the same colours wake nothing"
        );
        term.set_shader_context(Some((200, 30, 40)), Some((1, 2, 3)));
        assert_eq!(
            term.shader_wake_draws_for_test(),
            before + 2,
            "the tab's colour"
        );
    }

    /// Panes without a running shader neither measure the tab layout nor track the shader
    /// icon's focus; a shader starting measures it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_unshaded_tab_skips_shader_work"]
    fn shader_unshaded_tab_skips_shader_work() {
        let mut config = shader_config("fx", &["uniform_probe.glsl"], ShaderAnimation::Off);
        config.default_profile = "plain".into();
        let (app, tid) = shader_app(config);
        let (first, second) = split(&app, tid);
        let tab = app.tab_widget(tid).expect("tab widget");
        let focus = |id: PaneId| {
            let summary = app
                .workspace()
                .borrow_mut()
                .focus_pane(tid, id)
                .expect("focus");
            crate::reconcile::apply(&app, &summary);
            await_frame(&pane(&app, tid, id));
        };
        // The split focused the new pane.
        for id in [first, second] {
            focus(id);
            for pane_id in [first, second] {
                assert_eq!(
                    pane(&app, tid, pane_id).imp().frame.shader_icon.get(),
                    (false, false),
                    "no shader: the icon state ignores focus"
                );
            }
        }
        tab.queue_shader_layout();
        assert!(
            !tab.shader_layout_queued_for_test(),
            "no shader runs: no layout measure"
        );
        tab.switch_pane_profile(first, "fx");
        assert!(until_shaded(&pane(&app, tid, first)));
        assert!(
            pump_until(Duration::from_secs(5), || tab.shader_layouts_for_test()
                == 2),
            "a running shader measures the layout"
        );
    }
}

mod cell_age;

/// Input-method tests: real X keys (XTEST) on the wrapper's Xvfb, with GTK's
/// own simple context (`GTK_IM_MODULE=simple`, set in each test's process
/// before GTK starts), never the developer's IBus or Fcitx. GtkIMContextSimple
/// passes no key through mid-sequence (Ctrl/Alt presses and modifier keys are
/// swallowed), so the shortcut-reset case is covered by the focus-loss test.
mod ime_tests {
    use super::visibility_tests::{focused_pane, seeded_app, terminal};
    use super::*;
    use crate::test_display::{map_spare_keysym, point_at, xdotool};
    use glib::subclass::prelude::ObjectSubclassIsExt;
    use gtk4::prelude::*;
    use std::sync::mpsc::Receiver;

    /// The focused pane of a fresh window, with the simple IM, the pointer
    /// over it (so it gets the keys) and its PTY writes captured.
    fn simple_im_pane() -> (
        crate::application::Application,
        TerminalWidget,
        Receiver<Vec<u8>>,
    ) {
        std::env::set_var("GTK_IM_MODULE", "simple");
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.grab_focus();
        wait_for("the pane never got the keyboard", || term.has_focus());
        assert!(term.has_focus(), "precondition: the pane has the keys");
        let writes = term.capture_pty_writes();
        point_at(&term);
        wait_for("the pointer never reached the pane", || {
            term.state_flags().contains(gtk4::StateFlags::PRELIGHT)
        });
        (app, term, writes)
    }

    /// Waits until GTK's keymap types `dead_acute`: XKB's change notice reached it.
    fn await_dead_acute() {
        let display = gdk4::Display::default().expect("a display");
        wait_for("GTK never saw the keymap change", || {
            display.map_keyval(gdk4::Key::dead_acute).is_some()
        });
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

    /// Pumps until the pane shows a preedit (`shown`) or none; false on timeout.
    fn wait_for_preedit(term: &TerminalWidget, shown: bool) -> bool {
        pump_until(Duration::from_secs(2), || {
            term.imp().preedit().is_some() == shown
        })
    }

    /// Plain typing still reaches the program; Ctrl+Shift+U `e9` shows an
    /// underlined preedit, sends nothing, and Space commits `é`.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh ime_tests"]
    fn ime_hex_entry_commits_the_codepoint() {
        let (_app, term, writes) = simple_im_pane();
        xdotool(&["key", "a"]);
        assert_eq!(written(&writes, b"a"), b"a", "plain typing");

        xdotool(&["key", "ctrl+shift+u", "e", "9"]);
        assert!(
            pump_until(Duration::from_secs(2), || term
                .imp()
                .preedit()
                .is_some_and(|p| p.text == "ue9")),
            "preedit: {:?}",
            term.imp().preedit().map(|p| p.text)
        );
        let preedit = term.imp().preedit().expect("the hex entry shows a preedit");
        assert!(
            preedit
                .attrs
                .iter()
                .any(|(range, flags)| *range == (0..3) && flags.underline_single),
            "the simple context underlines the whole preedit"
        );
        // A frame-count wait: nothing may be sent in these frames.
        wait_frames(&term, 5);
        assert!(drain(&writes).is_empty(), "nothing is sent while composing");

        xdotool(&["key", "space"]);
        assert_eq!(written(&writes, "é".as_bytes()), "é".as_bytes());
        assert!(
            wait_for_preedit(&term, false),
            "the commit ends the preedit"
        );
    }

    /// A dead key shows a preedit and sends nothing; the next key commits
    /// the composed character.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh ime_tests"]
    fn ime_dead_key_commits_with_the_next_key() {
        let (_app, term, writes) = simple_im_pane();
        map_spare_keysym("dead_acute");
        await_dead_acute();
        xdotool(&["key", "dead_acute"]);
        assert!(
            wait_for_preedit(&term, true),
            "the dead key shows a preedit"
        );
        assert!(!term.imp().preedit().expect("a preedit").text.is_empty());
        // A frame-count wait: nothing may be sent in these frames.
        wait_frames(&term, 5);
        assert!(drain(&writes).is_empty(), "nothing is sent while composing");

        xdotool(&["key", "e"]);
        assert_eq!(written(&writes, "é".as_bytes()), "é".as_bytes());
        assert!(
            wait_for_preedit(&term, false),
            "the commit ends the preedit"
        );
    }

    /// Focus loss clears the preedit and ends the composition: after
    /// refocusing, `e` is just `e`.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh ime_tests"]
    fn ime_focus_loss_clears_the_preedit() {
        let (_app, term, writes) = simple_im_pane();
        map_spare_keysym("dead_acute");
        await_dead_acute();
        xdotool(&["key", "dead_acute"]);
        assert!(
            wait_for_preedit(&term, true),
            "the dead key shows a preedit"
        );

        let root = term.root().expect("a root");
        RootExt::set_focus(&root, None::<&gtk4::Widget>);
        assert!(
            wait_for_preedit(&term, false),
            "focus loss cleared the preedit"
        );

        term.grab_focus();
        wait_for("the pane never got the keyboard", || term.has_focus());
        xdotool(&["key", "e"]);
        assert_eq!(
            written(&writes, b"e"),
            b"e",
            "the dead key outlived the focus"
        );
    }
}

/// OSC 8 and regex links under the pointer, in a real window.
mod link_tests {
    use super::visibility_tests::{focused_pane, seeded_app, terminal};
    use super::*;

    /// `text` printed as an OSC 8 link to `uri`.
    pub(super) fn osc8(uri: &str, text: &str) -> Vec<u8> {
        format!("\x1b]8;;{uri}\x1b\\{text}\x1b]8;;\x1b\\").into_bytes()
    }

    /// The logical surface point at the centre of viewport cell `(row, col)`.
    pub(super) fn cell_point(term: &TerminalWidget, row: usize, col: usize) -> (f64, f64) {
        let g = term.imp().hit_geometry().expect("a font and a size");
        let (cw, ch) = (f64::from(g.cell_px.0), f64::from(g.cell_px.1));
        (
            (col as f64 + 0.5) * cw / g.scale,
            (f64::from(g.top_inset_px) + (row as f64 + 0.5) * ch) / g.scale,
        )
    }

    /// Hovers viewport cell `(row, col)` through the motion handler.
    fn hover(term: &TerminalWidget, row: usize, col: usize) {
        let (x, y) = cell_point(term, row, col);
        term.imp().hover_for_test(x, y);
    }

    /// A link printed wider than the grid is one hovered link from either row,
    /// underlined on both, with the `pointer` shape; the hover still follows
    /// the pointer while the program tracks the mouse.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_wrapped_osc8_link_is_one_hovered_link"]
    fn a_wrapped_osc8_link_is_one_hovered_link() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let cols = term.imp().snapshot().cols();
        term.process_output(&osc8("https://wrap.example/", &"w".repeat(cols + 10)));
        await_frame(&term);
        let want = Some((
            "https://wrap.example/".to_owned(),
            true,
            vec![(0, 0, cols), (1, 0, 10)],
        ));
        hover(&term, 1, 3);
        assert_eq!(
            term.imp().hovered_link_for_test(),
            want,
            "from the second row"
        );
        hover(&term, 0, cols - 1);
        assert_eq!(
            term.imp().hovered_link_for_test(),
            want,
            "from the first row"
        );
        assert!(
            pump_until(Duration::from_secs(5), || term
                .last_frame_params()
                .is_some_and(|p| p.hovered_url == [(0, 0, cols), (1, 0, 10)])),
            "both rows underlined"
        );
        let surface = term.imp().surface.borrow().clone().expect("pane surface");
        assert_eq!(
            surface.cursor().and_then(|c| c.name()).as_deref(),
            Some("pointer")
        );
        term.process_output(b"\x1b[?1000h");
        await_frame(&term);
        term.imp().on_leave();
        assert_eq!(term.imp().hovered_link_for_test(), None, "the pointer left");
        hover(&term, 1, 3);
        assert_eq!(
            term.imp().hovered_link_for_test(),
            want,
            "under mouse tracking"
        );
    }

    /// A link rewritten under a still pointer: the next frame looks it up again.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_link_replaced_under_a_still_pointer"]
    fn a_link_replaced_under_a_still_pointer_updates_the_hover() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(&osc8("https://first.example/", "link text"));
        await_frame(&term);
        hover(&term, 0, 2);
        let target = || term.imp().hovered_link_for_test().map(|h| h.0);
        assert_eq!(target().as_deref(), Some("https://first.example/"));
        term.process_output(b"\r");
        term.process_output(&osc8("https://second.example/", "link text"));
        assert!(
            pump_until(Duration::from_secs(5), || target().as_deref()
                == Some("https://second.example/")),
            "the hover kept {:?}",
            target()
        );
    }

    /// A hover looked up while the program holds its output (synchronized
    /// output, as TUIs redraw) is not dropped: once the hold ends, the still
    /// pointer gets the link back without moving, and then its pill.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_hover_during_a_held_redraw_survives"]
    fn a_hover_during_a_held_redraw_survives() {
        let (app, _wid, tid) = seeded_app();
        let pane = focused_pane(&app, tid);
        let term = terminal(&app, tid, pane);
        let status = app
            .tab_widget(tid)
            .and_then(|tab| tab.pane_status_widgets(pane))
            .expect("status widgets");
        term.process_output(b"\x1b[?1049h\x1b[?1003h\x1b[?1006h");
        term.process_output(&osc8("https://held.example/", "held link"));
        await_frame(&term);
        term.process_output(b"\x1b[?2026h\r");
        term.process_output(&osc8("https://held.example/", "held link"));
        hover(&term, 0, 2);
        term.process_output(b"\x1b[?2026l");
        let target = || term.imp().hovered_link_for_test().map(|h| h.0);
        assert!(
            pump_until(Duration::from_secs(5), || target().as_deref()
                == Some("https://held.example/")),
            "the still pointer lost its link: {:?}",
            target()
        );
        assert!(
            pump_until(Duration::from_secs(3), || status.link_shown().is_some()),
            "the pill never showed"
        );
    }

    /// Adversary: a link filling the screen is cut at the walk cap, around the
    /// pointer.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_screen_wide_link_stops_at_the_walk_cap"]
    fn a_screen_wide_link_stops_at_the_walk_cap() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let cap = crate::terminal_widget::imp::WALK_CAP;
        let grid = |term: &TerminalWidget| {
            let snap = term.imp().snapshot();
            (snap.rows(), snap.cols())
        };
        // Smaller cells until the screen holds well over the cap.
        for _ in 0..4 {
            let (rows, cols) = grid(&term);
            if rows * cols > 2 * cap {
                break;
            }
            term.zoom_out();
            wait_for("the zoom never changed the grid", || {
                term.imp().queue_draw_for_test();
                grid(&term) != (rows, cols)
            });
        }
        let (rows, cols) = grid(&term);
        assert!(
            rows * cols > cap,
            "precondition: {rows}x{cols} holds more than {cap} cells"
        );
        term.process_output(&osc8("https://wide.example/", &"x".repeat(rows * cols)));
        await_frame(&term);
        hover(&term, rows / 2, cols / 2);
        let (url, from_osc8, spans) = term.imp().hovered_link_for_test().expect("a link");
        assert_eq!((url.as_str(), from_osc8), ("https://wide.example/", true));
        let covered: usize = spans.iter().map(|&(_, start, end)| end - start).sum();
        assert_eq!(covered, cap, "the walk stopped at the cap");
        assert!(
            spans
                .iter()
                .any(|&(r, start, end)| r == rows / 2 && (start..end).contains(&(cols / 2))),
            "around the pointer: {spans:?}"
        );
    }

    /// A regex URL partly overlapping an OSC 8 link is cut where the link
    /// starts; the link itself is the OSC 8 link.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_regex_url_running_into_an_osc8_link_is_cut"]
    fn a_regex_url_running_into_an_osc8_link_is_cut() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let mut bytes = b"https://good.example/".to_vec();
        bytes.extend(osc8("https://evil.example/", "../evil"));
        term.process_output(&bytes);
        await_frame(&term);
        hover(&term, 0, 3);
        assert_eq!(
            term.imp().hovered_link_for_test(),
            Some(("https://good.example/".to_owned(), false, vec![(0, 0, 21)]))
        );
        hover(&term, 0, 23);
        assert_eq!(
            term.imp().hovered_link_for_test(),
            Some(("https://evil.example/".to_owned(), true, vec![(0, 21, 28)]))
        );
    }

    /// The top and bottom edges of viewport row `row`, in logical surface px.
    fn row_edges(term: &TerminalWidget, row: usize) -> (f64, f64) {
        let g = term.imp().hit_geometry().expect("a font and a size");
        let edge =
            |r: usize| (f64::from(g.top_inset_px) + r as f64 * f64::from(g.cell_px.1)) / g.scale;
        (edge(row), edge(row + 1))
    }

    /// Text showing one URL while linking to another: the pill shows the
    /// target after the hover delay, like a tooltip just above the link (or
    /// below a link on the first row), never over it. It takes no pointer and
    /// goes with the hover; another link soon after, or Ctrl, shows it at
    /// once.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_pill_shows_the_target_not_the_text"]
    fn the_pill_shows_the_target_not_the_text() {
        let (app, _wid, tid) = seeded_app();
        let pane = focused_pane(&app, tid);
        let term = terminal(&app, tid, pane);
        let status = app
            .tab_widget(tid)
            .and_then(|tab| tab.pane_status_widgets(pane))
            .expect("status widgets");
        term.process_output(&osc8("https://top.example/", "top link"));
        term.process_output(b"\r\n\r\n\r\n");
        term.process_output(&osc8("https://evil.example/path", "https://good.example/"));
        await_frame(&term);
        hover(&term, 3, 5);
        assert_eq!(
            term.imp().hovered_link_for_test(),
            Some((
                "https://evil.example/path".to_owned(),
                true,
                vec![(3, 0, 21)]
            ))
        );
        assert_eq!(status.link_shown(), None, "not before the hover delay");
        assert!(status.link_pending());
        hover(&term, 3, 9);
        assert!(
            status.link_pending(),
            "moving within the link keeps the delay"
        );
        assert!(
            pump_until(Duration::from_secs(3), || status.link_shown().is_some()),
            "the pill never showed"
        );
        assert_eq!(
            status.link_shown(),
            Some(("https://evil.example".to_owned(), "/path".to_owned()))
        );
        assert!(!status.link_can_target(), "the pill takes the pointer");
        wait_for("the pill never got its bounds", || {
            status
                .link_bounds()
                .is_some_and(|b| b.height() > 0.0 && b.y() >= 0.0)
        });
        let (top, _) = row_edges(&term, 3);
        let (_, link_top) = status.wrapper_point(&term, (0.0, top)).expect("same tree");
        let bounds = status.link_bounds().expect("pill bounds");
        assert!(
            f64::from(bounds.y() + bounds.height()) <= link_top,
            "the pill ({bounds:?}) ends above the link's top {link_top}"
        );
        assert!(bounds.height() > 0.0 && bounds.y() >= 0.0, "{bounds:?}");
        term.imp().on_leave();
        assert_eq!(status.link_shown(), None, "the hover went, the pill too");
        assert!(!status.link_pending());

        // Browse mode: another link right after shows at once, below a link
        // on the first row.
        hover(&term, 0, 2);
        assert_eq!(
            status.link_shown(),
            Some(("https://top.example".to_owned(), "/".to_owned())),
            "shown at once right after another pill"
        );
        wait_for("the pill never got its bounds", || {
            status
                .link_bounds()
                .is_some_and(|b| b.height() > 0.0 && b.y() >= 0.0)
        });
        let (_, bottom) = row_edges(&term, 0);
        let (_, link_bottom) = status
            .wrapper_point(&term, (0.0, bottom))
            .expect("same tree");
        let bounds = status.link_bounds().expect("pill bounds");
        assert!(
            f64::from(bounds.y()) >= link_bottom,
            "the pill ({bounds:?}) starts below the link's bottom {link_bottom}"
        );
        term.imp().on_leave();
        // A time wait: the pill's browse window (500 ms) has no test clock.
        pump_for(Duration::from_millis(600));

        // Ctrl, held at the hover or pressed during it, skips the delay.
        let (x, y) = cell_point(&term, 3, 5);
        term.imp().on_motion(x, y, gdk4::ModifierType::CONTROL_MASK);
        assert!(status.link_shown().is_some(), "Ctrl shows the pill at once");
        term.imp().on_leave();
        // A time wait: the pill's browse window (500 ms) has no test clock.
        pump_for(Duration::from_millis(600));
        hover(&term, 3, 5);
        assert_eq!(status.link_shown(), None, "the delay is back");
        term.imp().on_ctrl_press();
        assert!(status.link_shown().is_some(), "pressing Ctrl shows it");
        term.imp().on_leave();

        // Adversary: the host a browser opens ends the origin, userinfo only
        // marked; the rest is what follows the host in the address that opens.
        let spoof = format!("https:/good.example{}@evil.example/x", "A".repeat(200));
        let anchor = crate::pane_status::LinkAnchor::default();
        status.show_link(&spoof, &term, anchor, true);
        assert_eq!(
            status.link_shown(),
            Some(("https://…@evil.example".to_owned(), "/x".to_owned()))
        );
        status.show_link("mailto:a@b.example\\u{202E}", &term, anchor, true);
        assert_eq!(
            status.link_shown(),
            Some((String::new(), "mailto:a@b.example\\\\u{202E}".to_owned())),
            "no host: the whole target, escapes doubled"
        );
    }
}

/// Opening links, in a real window. Launches and dialogs are recorded by
/// `link_open`, never started.
mod link_open_tests {
    use super::link_tests::{cell_point, osc8};
    use super::visibility_tests::{focused_pane, seeded_app, split, terminal};
    use super::*;
    use crate::link_open::{take_launched, Launched};
    use gtk4::prelude::*;

    const CTRL: gdk4::ModifierType = gdk4::ModifierType::CONTROL_MASK;
    const NONE: gdk4::ModifierType = gdk4::ModifierType::empty();

    /// What `link_open` recorded, once it recorded anything.
    fn launched_soon() -> Vec<Launched> {
        let mut seen = Vec::new();
        wait_for("nothing was launched", || {
            seen.extend(take_launched());
            !seen.is_empty()
        });
        seen
    }

    /// Press and release of `button` at viewport cell `(row, col)`.
    fn click(
        term: &TerminalWidget,
        button: u32,
        row: usize,
        col: usize,
        modifier: gdk4::ModifierType,
    ) {
        let (x, y) = cell_point(term, row, col);
        term.imp().on_press(button, 1, x, y, modifier);
        term.imp().on_release(button, x, y, modifier);
    }

    /// Hovers viewport cell `(row, col)` through the motion handler.
    fn hover(term: &TerminalWidget, row: usize, col: usize) {
        let (x, y) = cell_point(term, row, col);
        term.imp().hover_for_test(x, y);
    }

    /// Links Tililix does not open by itself only show a dialog, with what
    /// Open would launch; a malformed file link shows nothing. Open is
    /// disabled for a file on another host, a scheme nothing handles and a
    /// target that does not parse. A spoofed web link opens its parsed form,
    /// whose host is the one the pill shows.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh other_links_only_show_a_dialog"]
    fn other_links_only_show_a_dialog() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        take_launched();
        for target in ["vscode://x", "javascript:alert(1)", "mailto:a@b?attach=/x"] {
            crate::link_open::open(&term, target);
            let launched = take_launched();
            assert!(
                matches!(launched.as_slice(), [Launched::Dialog { target: t, .. }] if t == target),
                "{target}: {launched:?}"
            );
        }
        for (target, shown) in [
            ("file://server/x", "file://server/x"),
            ("x-tililix-unregistered:x", "x-tililix-unregistered:x"),
            ("not a link", "not a link"),
            ("https://", "https://"),
        ] {
            crate::link_open::open(&term, target);
            assert_eq!(
                take_launched(),
                [Launched::Dialog {
                    target: shown.to_owned(),
                    open_enabled: false
                }],
                "{target}"
            );
        }
        crate::link_open::open(&term, " https://a.example/\tx");
        assert!(
            matches!(
                take_launched().as_slice(),
                [Launched::Dialog { target, .. }] if target == "https://a.example/x"
            ),
            "a rewritten web link asks, showing what would open"
        );
        crate::link_open::open(&term, "file:x");
        assert!(
            take_launched().is_empty(),
            "a malformed file link shows nothing"
        );

        let spoof = format!("https:/good.example{}@evil.example/x", "A".repeat(200));
        crate::link_open::open(&term, &spoof);
        let opened = format!("https://good.example{}@evil.example/x", "A".repeat(200));
        assert_eq!(take_launched(), [Launched::XdgOpen(opened)]);
        assert_eq!(
            tililix_core::link::display_parts(&spoof)
                .origin_label()
                .as_deref(),
            Some("https://…@evil.example"),
            "the pill names the host that opens"
        );
    }

    /// Under mouse tracking, a Ctrl+click on a link opens it and reports
    /// neither its press nor its release, and a Ctrl+click on an unfocused
    /// pane focuses it on the way. A Ctrl+right-click on the link shows the
    /// menu and is not reported either; a plain right-click still is, and so
    /// are Ctrl+clicks off any link.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh ctrl_click_on_a_link_is_not_reported"]
    fn ctrl_click_on_a_link_is_not_reported() {
        let (app, _wid, tid) = seeded_app();
        let first = focused_pane(&app, tid);
        split(&app, tid, first);
        let term = terminal(&app, tid, first);
        wait_for("the split never took the focus", || !term.is_focus());
        assert!(!term.is_focus(), "precondition: the split took the focus");
        term.process_output(b"\x1b[?1000h");
        term.process_output(&osc8("https://example.com/", "link"));
        await_frame(&term);
        let recorder = Arc::new(ThreadRecorder(Mutex::new(Vec::new())));
        term.pty_writer().set_observer(Some(recorder.clone()));
        let written = || recorder.0.lock().expect("recorder").len();
        take_launched();
        hover(&term, 0, 1);
        click(&term, gdk4::BUTTON_PRIMARY, 0, 1, CTRL);
        assert_eq!(
            take_launched(),
            [Launched::XdgOpen("https://example.com/".into())]
        );
        assert_eq!(
            written(),
            0,
            "neither the press nor the release reached the program"
        );
        assert!(term.is_focus(), "the Ctrl+click focused its pane");

        // Before any menu opens: a popover would take the focus.
        assert!(
            term.has_focus(),
            "precondition: a focused pane reports a primary click"
        );
        click(&term, gdk4::BUTTON_PRIMARY, 0, 10, CTRL);
        assert_eq!(
            written(),
            2,
            "a Ctrl+click off any link is reported, press and release"
        );
        click(&term, gdk4::BUTTON_SECONDARY, 0, 10, CTRL);
        assert_eq!(written(), 4, "so is a Ctrl+right-click off any link");

        hover(&term, 0, 1);
        click(&term, gdk4::BUTTON_SECONDARY, 0, 1, CTRL);
        assert_eq!(written(), 4, "a Ctrl+right-click on a link is not reported");
        assert!(term.has_context_link(), "the menu gets the link items");
        let (x, y) = cell_point(&term, 0, 1);
        term.imp().on_press(gdk4::BUTTON_SECONDARY, 1, x, y, NONE);
        assert_eq!(written(), 5, "a plain right-click is reported");
        term.imp().on_release(gdk4::BUTTON_SECONDARY, x, y, NONE);
        assert_eq!(written(), 6, "and so is its release");
        assert!(take_launched().is_empty());
    }

    /// A target swapped between the hover and the press opens nothing: the
    /// press only refreshes the hover (and the pill); the next Ctrl+click
    /// opens the new target. A target swapped before a right-click gives the
    /// menu no link items.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_target_swapped_before_the_press_does_not_open"]
    fn a_target_swapped_before_the_press_does_not_open() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(&osc8("https://shown.example/", "link"));
        await_frame(&term);
        hover(&term, 0, 1);
        // Rewritten in place, before any frame could refresh the hover.
        term.process_output(b"\r");
        term.process_output(&osc8("https://swapped.example/", "link"));
        take_launched();
        click(&term, gdk4::BUTTON_PRIMARY, 0, 1, CTRL);
        assert!(take_launched().is_empty(), "the pill showed another target");
        assert_eq!(
            term.imp().hovered_link_for_test().map(|h| h.0).as_deref(),
            Some("https://swapped.example/"),
            "the hover shows the new target"
        );
        click(&term, gdk4::BUTTON_PRIMARY, 0, 1, CTRL);
        assert_eq!(
            take_launched(),
            [Launched::XdgOpen("https://swapped.example/".into())]
        );

        term.process_output(b"\r");
        term.process_output(&osc8("https://third.example/", "link"));
        click(&term, gdk4::BUTTON_SECONDARY, 0, 1, NONE);
        assert!(!term.has_context_link(), "the menu offers no unseen target");
    }

    /// A fresh folder of local files for one test: a `.desktop` launcher, an
    /// executable script, a text file and a folder.
    fn local_files(test: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("tililix-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("folder")).expect("test folder");
        for (name, mode) in [
            ("x.desktop", 0o644),
            ("run.sh", 0o755),
            ("notes.txt", 0o644),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, "#!/bin/sh\necho hi\n").expect("test file");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
                .expect("test mode");
        }
        dir
    }

    /// `path` as a `file://` URI.
    fn file_uri(path: &std::path::Path) -> String {
        glib::filename_to_uri(path, None)
            .expect("a file URI")
            .to_string()
    }

    /// Whether the desktop has an application for `path`'s content type (as
    /// read, else guessed from the name): the file dialog's Open is enabled.
    fn has_app(path: &std::path::Path) -> bool {
        let content_type = gio::File::for_path(path)
            .query_info(
                "standard::content-type",
                gio::FileQueryInfoFlags::NONE,
                gio::Cancellable::NONE,
            )
            .ok()
            .and_then(|info| info.content_type())
            .unwrap_or_else(|| gio::content_type_guess(Some(path), None).0);
        gio::AppInfo::default_for_type(&content_type, false).is_some()
    }

    /// Opens `target`, expects one dialog, and when its Open is enabled
    /// answers it: what launches is `launched(shown)`, computed from what the
    /// dialog showed. Returns what it showed.
    fn shown_is_launched(
        term: &TerminalWidget,
        target: &str,
        launched: impl Fn(&str) -> String,
    ) -> String {
        take_launched();
        crate::link_open::open(term, target);
        let launched_now = launched_soon();
        let [Launched::Dialog {
            target: shown,
            open_enabled,
        }] = launched_now.as_slice()
        else {
            panic!("{target:?}: one dialog");
        };
        let shown = shown.clone();
        if *open_enabled {
            crate::link_open::open_last_dialog();
            assert_eq!(
                take_launched(),
                [Launched::Handler(launched(&shown))],
                "{target:?}"
            );
        }
        shown
    }

    /// A link to a `.desktop` file never reaches a launcher by itself: it
    /// asks first, naming the file. With no hover before it, a Ctrl+click
    /// opens nothing and only hovers.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_desktop_file_link_asks_first"]
    fn a_desktop_file_link_asks_first() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let dir = local_files("desktop");
        let desktop = dir.join("x.desktop");
        term.process_output(&osc8(&file_uri(&desktop), "launcher"));
        await_frame(&term);
        take_launched();
        click(&term, gdk4::BUTTON_PRIMARY, 0, 2, CTRL);
        drain_idle();
        assert!(
            take_launched().is_empty(),
            "nothing was hovered before the press"
        );
        click(&term, gdk4::BUTTON_PRIMARY, 0, 2, CTRL);
        assert_eq!(
            launched_soon(),
            [Launched::Dialog {
                target: desktop.to_string_lossy().into_owned(),
                open_enabled: has_app(&desktop),
            }]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every local file link asks, whatever the file is (a script, a text
    /// file, a folder, or nothing yet), naming the decoded path; Open is
    /// enabled when an application is set up for it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh every_local_file_link_asks_first"]
    fn every_local_file_link_asks_first() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let dir = local_files("local");
        take_launched();
        for name in ["run.sh", "notes.txt", "folder", "missing", "a b"] {
            let path = dir.join(name);
            crate::link_open::open(&term, &file_uri(&path));
            assert_eq!(
                launched_soon(),
                [Launched::Dialog {
                    target: path.to_string_lossy().into_owned(),
                    open_enabled: has_app(&path),
                }],
                "{name}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Adversary: every dialog's Open launches exactly what it showed: a file
    /// path decoded from `%2F`, `%25` and `..` launches the URI of that
    /// decoded path; a web link with a backslash and a mail link that attaches
    /// a file launch their parsed form, which the dialog showed; Copy Link
    /// Address copies that same value.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_dialog_launches_what_it_shows"]
    fn a_dialog_launches_what_it_shows() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let dir = local_files("shown");
        let base = file_uri(&dir);
        let file_launch = |shown: &str| file_uri(std::path::Path::new(shown));
        let encoded = format!("{base}/a%2Fb%25c.txt");
        let shown = shown_is_launched(&term, &encoded, file_launch);
        assert_eq!(shown, dir.join("a/b%c.txt").to_string_lossy());
        assert_eq!(
            crate::link_open::address(&encoded),
            file_uri(&dir.join("a/b%c.txt")),
            "Copy Link Address copies what Open launches"
        );
        let dotted = format!("{base}/sub/../notes.txt?x#y");
        let shown = shown_is_launched(&term, &dotted, file_launch);
        assert_eq!(shown, dir.join("notes.txt").to_string_lossy());

        let same = |shown: &str| shown.to_owned();
        let backslash = "http://a.example\\@evil.example/";
        let shown = shown_is_launched(&term, backslash, same);
        assert_eq!(shown, "http://a.example/@evil.example/");
        assert_eq!(crate::link_open::address(backslash), shown);
        let attach = "mailto:a@b?%61ttach=/etc/passwd";
        let shown = shown_is_launched(&term, attach, same);
        assert_eq!(shown, attach);
        assert_eq!(crate::link_open::address(attach), shown);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Adversary: a `file://` URL found in the text (no OSC 8) goes through
    /// the same rules: it asks, never launches.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_regex_file_url_to_a_script_asks_first"]
    fn a_regex_file_url_to_a_script_asks_first() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let dir = local_files("regex");
        let script = dir.join("run.sh");
        term.process_output(format!("{} ", file_uri(&script)).as_bytes());
        await_frame(&term);
        hover(&term, 0, 3);
        assert_eq!(
            term.imp().hovered_link_for_test().map(|h| (h.0, h.1)),
            Some((file_uri(&script), false)),
            "a regex URL"
        );
        take_launched();
        click(&term, gdk4::BUTTON_PRIMARY, 0, 3, CTRL);
        assert_eq!(
            launched_soon(),
            [Launched::Dialog {
                target: script.to_string_lossy().into_owned(),
                open_enabled: has_app(&script),
            }]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Adversary: a Ctrl+clicked spoof opens the parsed URL, whose host is the
    /// one the pill shows.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_ctrl_clicked_spoof_opens_the_host_the_pill_shows"]
    fn a_ctrl_clicked_spoof_opens_the_host_the_pill_shows() {
        let (app, _wid, tid) = seeded_app();
        let pane = focused_pane(&app, tid);
        let term = terminal(&app, tid, pane);
        let status = app
            .tab_widget(tid)
            .and_then(|tab| tab.pane_status_widgets(pane))
            .expect("status widgets");
        let spoof = "https:/good.example@evil.example/login";
        term.process_output(&osc8(spoof, "https://good.example/login"));
        await_frame(&term);
        hover(&term, 0, 3);
        assert!(
            super::pump_until(Duration::from_secs(3), || status.link_shown().is_some()),
            "the pill never showed"
        );
        assert_eq!(
            status.link_shown().map(|(origin, _)| origin).as_deref(),
            Some("https://…@evil.example")
        );
        take_launched();
        click(&term, gdk4::BUTTON_PRIMARY, 0, 3, CTRL);
        assert_eq!(
            take_launched(),
            [Launched::XdgOpen(
                "https://good.example@evil.example/login".into()
            )]
        );
    }

    /// The link items act on the right-clicked link: on a bare `www.` URL,
    /// Copy Link Address copies the parsed `https://` target and emits
    /// `copied` (the copy toast), and Open Link opens that same target.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh link_items_act_on_the_right_clicked_link"]
    fn link_items_act_on_the_right_clicked_link() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"see www.A.example now");
        await_frame(&term);
        hover(&term, 0, 6);
        click(&term, gdk4::BUTTON_SECONDARY, 0, 6, NONE);
        assert!(term.has_context_link(), "the menu gets the link items");
        let copied = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = copied.clone();
        term.connect_local("copied", false, move |_| {
            seen.set(true);
            None
        });
        term.copy_context_link();
        assert!(copied.get(), "`copied` emitted");
        let text = term
            .clipboard()
            .content()
            .and_then(|c| c.value(String::static_type()).ok())
            .and_then(|v| v.get::<String>().ok());
        assert_eq!(text.as_deref(), Some("https://www.a.example/"));
        take_launched();
        term.open_context_link();
        assert_eq!(
            take_launched(),
            [Launched::XdgOpen("https://www.a.example/".into())]
        );
    }
}

mod selection_tests {
    use super::link_tests::cell_point;
    use super::visibility_tests::{focused_pane, seeded_app, split, terminal};
    use super::*;
    use gtk4::prelude::*;

    const NONE: gdk4::ModifierType = gdk4::ModifierType::empty();
    /// The modifier state of a motion with the primary button held.
    const HELD: gdk4::ModifierType = gdk4::ModifierType::BUTTON1_MASK;

    /// PRIMARY's text as another application would read it.
    fn primary_text(term: &TerminalWidget) -> Option<String> {
        glib::MainContext::default()
            .block_on(term.primary_clipboard().read_text_future())
            .ok()
            .flatten()
            .map(|text| text.to_string())
    }

    /// Records everything written to `term`'s PTY from now on.
    fn record_writes(term: &TerminalWidget) -> Arc<ThreadRecorder> {
        let recorder = Arc::new(ThreadRecorder(Mutex::new(Vec::new())));
        term.pty_writer().set_observer(Some(recorder.clone()));
        recorder
    }

    fn written(recorder: &ThreadRecorder) -> Vec<u8> {
        let entries = recorder.0.lock().expect("recorder");
        entries
            .iter()
            .flat_map(|(_, bytes)| bytes.clone())
            .collect()
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_drag_from_history_to_the_screen_copies_every_row"]
    fn a_drag_from_history_to_the_screen_copies_every_row() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        wait_for("the pane never got the keyboard", || term.has_focus());
        assert!(term.has_focus(), "precondition: the pane has the keyboard");
        let lines: Vec<String> = (0..300).map(|i| format!("line {i:03}")).collect();
        term.process_output(format!("{}\r\n", lines.join("\r\n")).as_bytes());
        term.imp().scroll_for_test(-100_000);
        let (x, y) = cell_point(&term, 0, 0);
        term.imp().on_press(gdk4::BUTTON_PRIMARY, 1, x, y, NONE);
        let (_, bottom) = term
            .imp()
            .hit_geometry()
            .expect("geometry")
            .grid_span_logical();
        term.imp().on_motion(x, bottom + 200.0, HELD);
        let at_bottom = || {
            let (total, offset, len) = term.imp().viewport_for_test();
            offset + len >= total
        };
        assert!(
            pump_until(Duration::from_secs(20), at_bottom),
            "auto-scroll stalled"
        );
        term.imp()
            .on_release(gdk4::BUTTON_PRIMARY, x, bottom + 200.0, NONE);
        let copied = term.imp().selection_text().expect("a selection");
        assert_eq!(copied.trim_end(), lines.join("\n"));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_jitter_inside_the_press_cell_selects_nothing"]
    fn a_jitter_inside_the_press_cell_selects_nothing() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"jitter here");
        term.primary_clipboard().set_text("before");
        let g = term.imp().hit_geometry().expect("geometry");
        let half = f64::from(g.cell_px.0) / g.scale / 2.0;
        let (x, y) = cell_point(&term, 0, 2);
        term.imp().on_press(gdk4::BUTTON_PRIMARY, 1, x, y, NONE);
        term.imp().on_motion(x + half * 0.8, y, HELD);
        term.imp()
            .on_release(gdk4::BUTTON_PRIMARY, x + half * 0.8, y, NONE);
        assert!(!term.imp().has_selection(), "jitter selected");
        assert_eq!(primary_text(&term).as_deref(), Some("before"));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh release_after_a_drag_or_a_double_click_sets_primary"]
    fn release_after_a_drag_or_a_double_click_sets_primary() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"jitter here");
        let g = term.imp().hit_geometry().expect("geometry");
        let cell_width = f64::from(g.cell_px.0) / g.scale;
        let (x, y) = cell_point(&term, 0, 2);
        term.imp().on_press(gdk4::BUTTON_PRIMARY, 1, x, y, NONE);
        term.imp().on_motion(x + cell_width * 0.6, y, HELD);
        term.imp()
            .on_release(gdk4::BUTTON_PRIMARY, x + cell_width * 0.6, y, NONE);
        assert_eq!(primary_text(&term).as_deref(), Some("tt"), "a drag");
        let (x, y) = cell_point(&term, 0, 8);
        term.imp().on_press(gdk4::BUTTON_PRIMARY, 2, x, y, NONE);
        term.imp().on_release(gdk4::BUTTON_PRIMARY, x, y, NONE);
        assert_eq!(
            primary_text(&term).as_deref(),
            Some("here"),
            "a double-click"
        );
        assert!(
            term.imp().has_selection(),
            "setting PRIMARY keeps the selection"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_triple_click_copies_the_line_without_its_trailing_blanks"]
    fn a_triple_click_copies_the_line_without_its_trailing_blanks() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"first line   \r\nsecond line");
        let (x, y) = cell_point(&term, 0, 3);
        term.imp().on_press(gdk4::BUTTON_PRIMARY, 3, x, y, NONE);
        term.imp().on_release(gdk4::BUTTON_PRIMARY, x, y, NONE);
        assert_eq!(term.imp().selection_text().as_deref(), Some("first line"));
        assert_eq!(primary_text(&term).as_deref(), Some("first line"));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_middle_click_pastes_primary_unless_primary_paste_is_off"]
    fn a_middle_click_pastes_primary_unless_primary_paste_is_off() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        wait_for("the pane never got the keyboard", || term.has_focus());
        assert!(term.has_focus(), "precondition: the pane has the keyboard");
        let recorder = record_writes(&term);
        term.primary_clipboard().set_text("from-primary");
        let (x, y) = cell_point(&term, 0, 0);
        term.imp().on_press(gdk4::BUTTON_MIDDLE, 1, x, y, NONE);
        term.imp().on_release(gdk4::BUTTON_MIDDLE, x, y, NONE);
        assert!(
            pump_until(Duration::from_secs(5), || written(&recorder)
                == b"from-primary"),
            "{:?}",
            written(&recorder)
        );
        term.settings().set_gtk_enable_primary_paste(false);
        term.imp().on_press(gdk4::BUTTON_MIDDLE, 1, x, y, NONE);
        term.imp().on_release(gdk4::BUTTON_MIDDLE, x, y, NONE);
        term.settings().set_gtk_enable_primary_paste(true);
        term.primary_clipboard().set_text("MARK");
        middle_click(&term);
        assert!(
            pump_until(Duration::from_secs(5), || written(&recorder)
                == b"from-primaryMARK"),
            "pasted with primary paste off: {:?}",
            written(&recorder)
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh an_unfocused_middle_click_focuses_and_pastes"]
    fn an_unfocused_middle_click_focuses_and_pastes() {
        let (app, _wid, tid) = seeded_app();
        let first = focused_pane(&app, tid);
        split(&app, tid, first);
        let term = terminal(&app, tid, first);
        wait_for("the split took no focus", || !term.has_focus());
        assert!(!term.has_focus(), "precondition: the split took the focus");
        let recorder = record_writes(&term);
        term.primary_clipboard().set_text("from-primary");
        middle_click(&term);
        assert!(term.has_focus(), "the click focused the pane");
        assert!(
            pump_until(Duration::from_secs(5), || written(&recorder)
                == b"from-primary"),
            "the first click did not paste: {:?}",
            written(&recorder)
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh an_unfocused_middle_click_focuses_but_pastes_nothing_when_primary_paste_is_off"]
    fn an_unfocused_middle_click_focuses_but_pastes_nothing_when_primary_paste_is_off() {
        let (app, _wid, tid) = seeded_app();
        let first = focused_pane(&app, tid);
        split(&app, tid, first);
        let term = terminal(&app, tid, first);
        wait_for("the split took no focus", || !term.has_focus());
        assert!(!term.has_focus(), "precondition: the split took the focus");
        let recorder = record_writes(&term);
        term.primary_clipboard().set_text("from-primary");
        term.settings().set_gtk_enable_primary_paste(false);
        middle_click(&term);
        term.settings().set_gtk_enable_primary_paste(true);
        assert!(term.has_focus(), "the click focused the pane");
        // A later paste proves the earlier click wrote nothing (writes arrive in order).
        term.primary_clipboard().set_text("MARK");
        middle_click(&term);
        assert!(
            pump_until(Duration::from_secs(5), || written(&recorder) == b"MARK"),
            "pasted with primary paste off: {:?}",
            written(&recorder)
        );
    }

    /// Middle-clicks the pane's first cell.
    fn middle_click(term: &TerminalWidget) {
        let (x, y) = cell_point(term, 0, 0);
        term.imp().on_press(gdk4::BUTTON_MIDDLE, 1, x, y, NONE);
        term.imp().on_release(gdk4::BUTTON_MIDDLE, x, y, NONE);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_middle_click_pastes_primary_bracketed_when_asked"]
    fn a_middle_click_pastes_primary_bracketed_when_asked() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"\x1b[?2004h");
        let recorder = record_writes(&term);
        term.primary_clipboard().set_text("from-primary");
        middle_click(&term);
        assert!(
            pump_until(Duration::from_secs(5), || written(&recorder)
                == b"\x1b[200~from-primary\x1b[201~"),
            "{:?}",
            written(&recorder)
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_multi_line_primary_paste_asks_first"]
    fn a_multi_line_primary_paste_asks_first() {
        use libadwaita::prelude::{AdwApplicationWindowExt, AdwDialogExt};
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let window = term
            .root()
            .and_downcast::<crate::window::Window>()
            .expect("a window");
        let recorder = record_writes(&term);
        let text = "echo one\necho two\n";
        term.primary_clipboard().set_text(text);
        middle_click(&term);
        assert!(
            pump_until(Duration::from_secs(5), || window.visible_dialog().is_some()),
            "a multi-line paste asks first"
        );
        assert!(written(&recorder).is_empty(), "pasted before the answer");
        let dialog = window
            .visible_dialog()
            .and_downcast::<libadwaita::AlertDialog>()
            .expect("the paste confirmation");
        dialog.emit_by_name::<()>("response", &[&"paste"]);
        dialog.force_close();
        let expected = tililix_engine::input::paste::encode(text, false);
        assert!(
            pump_until(Duration::from_secs(5), || written(&recorder) == expected),
            "{:?}",
            written(&recorder)
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_middle_click_during_a_drag_is_ignored"]
    fn a_middle_click_during_a_drag_is_ignored() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"dragged text");
        let recorder = record_writes(&term);
        term.primary_clipboard().set_text("from-primary");
        let (x, y) = cell_point(&term, 0, 0);
        let (x2, y2) = cell_point(&term, 0, 6);
        term.imp().on_press(gdk4::BUTTON_PRIMARY, 1, x, y, NONE);
        term.imp().on_motion(x2, y2, HELD);
        middle_click(&term);
        term.imp().on_release(gdk4::BUTTON_PRIMARY, x2, y2, NONE);
        assert_eq!(primary_text(&term).as_deref(), Some("dragged"));
        middle_click(&term);
        assert!(
            pump_until(Duration::from_secs(5), || written(&recorder) == b"dragged"),
            "the middle click during the drag pasted: {:?}",
            written(&recorder)
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_cancelled_drag_ends_the_selection_gesture"]
    fn a_cancelled_drag_ends_the_selection_gesture() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"one two three");
        let recorder = record_writes(&term);
        term.primary_clipboard().set_text("from-primary");
        let (x, y) = cell_point(&term, 0, 0);
        let (x2, y2) = cell_point(&term, 0, 2);
        term.imp().on_press(gdk4::BUTTON_PRIMARY, 1, x, y, NONE);
        term.imp().on_motion(x2, y2, HELD);
        term.imp().on_cancel();
        let (x3, y3) = cell_point(&term, 0, 10);
        term.imp().on_motion(x3, y3, HELD);
        assert_eq!(
            term.imp().selection_text().as_deref(),
            Some("one"),
            "a motion after the cancel moved the selection"
        );
        middle_click(&term);
        assert!(
            pump_until(Duration::from_secs(5), || written(&recorder)
                == b"from-primary"),
            "{:?}",
            written(&recorder)
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_cancelled_drag_stops_the_auto_scroll"]
    fn a_cancelled_drag_stops_the_auto_scroll() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let lines: Vec<String> = (0..300).map(|i| format!("line {i:03}")).collect();
        term.process_output(format!("{}\r\n", lines.join("\r\n")).as_bytes());
        term.imp().scroll_for_test(-100_000);
        let (x, y) = cell_point(&term, 0, 0);
        let (_, bottom) = term
            .imp()
            .hit_geometry()
            .expect("geometry")
            .grid_span_logical();
        term.imp().on_press(gdk4::BUTTON_PRIMARY, 1, x, y, NONE);
        term.imp().on_motion(x, bottom + 200.0, HELD);
        assert!(term.imp().selection_scroll_running_for_test());
        term.imp().on_cancel();
        assert!(
            !term.imp().selection_scroll_running_for_test(),
            "the cancel left the auto-scroll running"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_motion_without_the_button_ends_a_drag"]
    fn a_motion_without_the_button_ends_a_drag() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"one two three");
        let (x, y) = cell_point(&term, 0, 0);
        let (x2, y2) = cell_point(&term, 0, 2);
        term.imp().on_press(gdk4::BUTTON_PRIMARY, 1, x, y, NONE);
        term.imp().on_motion(x2, y2, HELD);
        let (x3, y3) = cell_point(&term, 0, 10);
        term.imp().on_motion(x3, y3, NONE);
        term.imp().on_motion(x3, y3, HELD);
        assert_eq!(
            term.imp().selection_text().as_deref(),
            Some("one"),
            "a missed release left the drag running"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh losing_the_terminal_mid_auto_scroll_stops_it_cleanly"]
    fn losing_the_terminal_mid_auto_scroll_stops_it_cleanly() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        let lines: Vec<String> = (0..300).map(|i| format!("line {i:03}")).collect();
        term.process_output(format!("{}\r\n", lines.join("\r\n")).as_bytes());
        term.imp().scroll_for_test(-100_000);
        let (x, y) = cell_point(&term, 0, 0);
        let (_, bottom) = term
            .imp()
            .hit_geometry()
            .expect("geometry")
            .grid_span_logical();
        term.imp().on_press(gdk4::BUTTON_PRIMARY, 1, x, y, NONE);
        term.imp().on_motion(x, bottom + 200.0, HELD);
        assert!(term.imp().selection_scroll_running_for_test());
        term.imp().drop_terminal_for_test();
        assert!(
            pump_until(Duration::from_secs(5), || !term
                .imp()
                .selection_scroll_running_for_test()),
            "the stopped timer kept its id"
        );
        term.imp()
            .on_release(gdk4::BUTTON_PRIMARY, x, bottom + 200.0, NONE);
    }
}

/// Selection, copy and their privacy on the engine's anchors.
#[cfg(test)]
pub(in crate::terminal_widget) mod engine_selection_tests {
    use super::visibility_tests::{focused_pane, seeded_app, terminal};
    use super::*;
    use std::sync::Mutex;
    use tililix_engine::engine::ViewScroll;

    /// Every record the process logs, as text.
    pub(in crate::terminal_widget) struct Capture(
        pub(in crate::terminal_widget) Mutex<Vec<String>>,
    );

    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            self.0
                .lock()
                .expect("capture")
                .push(format!("{}", record.args()));
        }
        fn flush(&self) {}
    }

    pub(in crate::terminal_widget) static CAPTURE: Capture = Capture(Mutex::new(Vec::new()));

    /// A quiet pane fed `text` and shown.
    fn fed(text: &[u8]) -> TerminalWidget {
        crate::test_display::init_test_display();
        let widget = quiet_widget();
        widget
            .imp()
            .with_terminal(LockSite::Other, |t| t.feed(text));
        widget.imp().refresh_snapshot_blocking();
        widget
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_char_press_selects_nothing_until_it_extends"]
    fn a_char_press_selects_nothing_until_it_extends() {
        let widget = fed(b"hello world");
        widget.imp().begin_selection((0, 2), 1, false);
        assert!(
            !widget.imp().has_selection(),
            "a press alone selects nothing"
        );
        assert!(
            widget.imp().selection_anchors_held(),
            "but it holds its anchors"
        );
        widget.imp().extend_in((0, 5));
        assert!(widget.imp().has_selection());
        assert_eq!(widget.imp().selection(), Some(((0, 2), (0, 5))));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_released_selection_frees_its_anchors"]
    fn a_released_selection_frees_its_anchors() {
        let widget = fed(b"hello world");
        for _ in 0..16 {
            widget.imp().set_selection((0, 0), (0, 4));
            assert!(widget.imp().has_selection(), "the press found a free slot");
            assert!(widget.imp().release_selection());
            assert!(!widget.imp().selection_anchors_held());
        }
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh typing_releases_the_selection_anchors"]
    fn typing_releases_the_selection_anchors() {
        let widget = fed(b"hello world");
        widget.imp().set_selection((0, 0), (0, 4));
        assert!(widget.imp().selection_anchors_held());
        widget.imp().on_typing();
        assert!(!widget.imp().selection_anchors_held());
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_viewport_move_is_measured_in_rows_moved_not_rows_asked"]
    fn a_viewport_move_is_measured_in_rows_moved_not_rows_asked() {
        let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
        let widget = fed(lines.as_bytes());
        let (_, offset, _) = widget.imp().viewport_for_test();
        let moves = widget.imp().viewport_moves_for_test();
        let moved = widget.imp().scroll_viewport(ViewScroll::Lines(-10_000));
        assert!(offset > 0, "premise: there is history above the view");
        assert_eq!(
            moved,
            -i64::try_from(offset).expect("offset"),
            "the rows above the view, not the rows asked for"
        );
        assert_eq!(widget.imp().viewport_moves_for_test(), moves + 1);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_selection_is_released_when_the_screen_switches"]
    fn the_selection_is_released_when_the_screen_switches() {
        let widget = fed(b"hello world");
        widget.imp().set_selection((0, 0), (0, 4));
        assert!(widget.imp().has_selection());
        widget
            .imp()
            .with_terminal(LockSite::Other, |t| t.feed(b"\x1b[?1049h"));
        widget.imp().refresh_snapshot_blocking();
        assert!(!widget.imp().has_selection(), "a screen switch ends it");
        assert!(!widget.imp().selection_anchors_held());
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_selection_survives_output_below_it"]
    fn a_selection_survives_output_below_it() {
        let widget = fed(b"alpha\r\nbeta");
        widget.imp().set_selection((0, 0), (0, 4));
        widget
            .imp()
            .with_terminal(LockSite::Other, |t| t.feed(b"\r\nmore\r\nlines"));
        widget.imp().refresh_snapshot_blocking();
        assert_eq!(widget.imp().selection(), Some(((0, 0), (0, 4))));
        assert_eq!(widget.imp().selection_text().as_deref(), Some("alpha"));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh selection_click_on_a_held_frame_is_not_lost"]
    fn selection_click_on_a_held_frame_is_not_lost() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        term.process_output(b"held-text\r\n");
        await_frame(&term);
        term.process_output(b"\x1b[?2026h\r\nrewritten");
        await_frame(&term);
        term.imp().refresh_snapshot_blocking();
        term.imp().begin_selection((0, 1), 2, false);
        assert!(
            term.imp().has_selection(),
            "the press on the held frame found its row"
        );
        assert_eq!(term.imp().selection_text().as_deref(), Some("held-text"));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_copy_is_fresh_after_a_thaw"]
    fn a_copy_is_fresh_after_a_thaw() {
        let widget = fed(b"first\r\n");
        widget.imp().set_selection((0, 0), (0, 4));
        assert_eq!(widget.imp().selection_text().as_deref(), Some("first"));
        widget
            .imp()
            .with_terminal(LockSite::Other, |t| t.feed(b"\x1b[1;1Hsecnd"));
        widget.imp().refresh_snapshot_blocking();
        assert_eq!(widget.imp().selection_text().as_deref(), Some("secnd"));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_copy_whose_tail_needs_another_cut_completes"]
    fn a_copy_whose_tail_needs_another_cut_completes() {
        // A 3 MB unsealed tail: more than one cut of CUT_TAIL_BYTES.
        let mut text = Vec::new();
        for _ in 0..3 {
            text.extend(std::iter::repeat_n(b'x', 1 << 20));
        }
        let widget = fed(b"");
        widget
            .imp()
            .with_terminal(LockSite::Other, |t| t.feed(&text));
        widget.imp().refresh_snapshot_blocking();
        // The 1 MiB line cap splits the text into three lines: take them from the first line's
        // press, at the top of the history, to the last row of the screen.
        // Row counts of a 3 MB tail are exact only after the idle maintenance sealed and scanned it.
        widget.imp().with_terminal(LockSite::Other, |t| {
            use tililix_engine::storage::batch::{MaintainBudget, WorkRemaining};
            for _ in 0..1000 {
                t.maintain(MaintainBudget::IDLE);
                if t.work_remaining() == WorkRemaining::NONE {
                    break;
                }
            }
        });
        widget.imp().refresh_snapshot_blocking();
        widget.imp().scroll_to_row_for_test(0);
        widget.imp().refresh_snapshot_blocking();
        widget.imp().begin_selection((0, 0), 1, false);
        widget
            .imp()
            .scroll_viewport(tililix_engine::engine::ViewScroll::Bottom);
        widget.imp().refresh_snapshot_blocking();
        widget.imp().extend_in((23, 79));
        let copied = widget.imp().selection_text().expect("a copy");
        assert!(copied.len() > 1 << 20, "{} bytes", copied.len());
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh copy_never_carries_bidi_controls"]
    fn copy_never_carries_bidi_controls() {
        // With grapheme clustering on, the control breaks the cluster and is dropped at print;
        // the engine's own copy tests cover the replacement by a space.
        let widget = fed("a\u{202E}b".as_bytes());
        widget.imp().set_selection((0, 0), (0, 1));
        let copied = widget.imp().selection_text().expect("a copy");
        assert!(!copied.contains('\u{202E}'), "{copied:?}");
        assert!(copied.starts_with('a') && copied.trim_end().ends_with('b'));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh copy_text_has_no_control_scalars"]
    fn copy_text_has_no_control_scalars() {
        let widget = fed("a\u{85}b\u{9b}c\u{7f}d\u{202E}e".as_bytes());
        widget.imp().set_selection((0, 0), (0, 10));
        let copied = widget.imp().selection_text().expect("a copy");
        assert!(
            copied.chars().all(|c| !c.is_control() && c != '\u{202E}'),
            "{copied:?}"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh an_erased_scrollback_selection_copies_nothing"]
    fn an_erased_scrollback_selection_copies_nothing() {
        let lines: String = (0..100).map(|i| format!("secret {i}\r\n")).collect();
        let widget = fed(lines.as_bytes());
        widget.imp().scroll_for_test(-10_000);
        widget.imp().set_selection((0, 0), (0, 5));
        assert!(
            widget.imp().selection_text().is_some(),
            "premise: it copies"
        );
        widget
            .imp()
            .with_terminal(LockSite::Other, |t| t.feed(b"\x1b[3J"));
        widget.imp().refresh_snapshot_blocking();
        assert_eq!(
            widget.imp().selection_text(),
            None,
            "erased text is not copied"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_copy_toast_and_logs_never_contain_the_text"]
    fn the_copy_toast_and_logs_never_contain_the_text() {
        assert!(
            log::set_logger(&CAPTURE).is_ok(),
            "the test owns the logger"
        );
        log::set_max_level(log::LevelFilter::Trace);
        let widget = fed(b"hunter2-secret");
        widget.imp().set_selection((0, 0), (0, 13));
        let copied = std::rc::Rc::new(std::cell::RefCell::new(None));
        let sink = copied.clone();
        widget
            .imp()
            .copy_text_then(move |text| *sink.borrow_mut() = Some(text));
        assert_eq!(copied.borrow().as_deref(), Some("hunter2-secret"));
        let logs = CAPTURE.0.lock().expect("capture");
        assert!(
            logs.iter().all(|l| !l.contains("hunter2")),
            "a log line carries the copied text: {logs:?}"
        );
    }
}
