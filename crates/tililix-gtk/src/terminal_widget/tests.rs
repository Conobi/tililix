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

/// Visibility, blink and synchronized-output display tests. Run each via
/// `scripts/gtk-test.sh <name>`.
mod visibility_tests {
    use super::*;
    use crate::application::Application;
    use gtk4::prelude::*;
    use tililix_core::{PaneId, SplitDirection, TabId, WindowId};

    /// Pumps the main loop for about `rounds` ms.
    fn pump(rounds: usize) {
        let ctx = glib::MainContext::default();
        for _ in 0..rounds {
            ctx.iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// One window, one tab, one pane.
    fn seeded_app() -> (Application, WindowId, TabId) {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let app = Application::default();
        crate::cli_ops::open_window(&app, None);
        pump(300);
        let (wid, tid) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            (ws.windows()[0].id, ws.windows()[0].tabs[0])
        };
        (app, wid, tid)
    }

    fn focused_pane(app: &Application, tid: TabId) -> PaneId {
        app.workspace()
            .borrow()
            .tab(tid)
            .expect("tab")
            .layout
            .focused()
    }

    fn terminal(app: &Application, tid: TabId, pane: PaneId) -> TerminalWidget {
        app.tab_widget(tid)
            .expect("tab widget")
            .terminal_for(pane)
            .expect("terminal")
    }

    /// Adds a second tab, brings `first` back to the front; returns the new tab.
    fn background_tab(app: &Application, wid: WindowId, first: TabId) -> TabId {
        let created = app
            .workspace()
            .borrow_mut()
            .new_tab_in_window(wid, 1, None)
            .expect("a second tab");
        let bg = created.created_tabs[0];
        crate::reconcile::apply(app, &created);
        pump(300);
        activate(app, wid, first);
        bg
    }

    fn activate(app: &Application, wid: WindowId, tid: TabId) {
        let summary = app
            .workspace()
            .borrow_mut()
            .activate_tab(wid, tid)
            .expect("activate");
        crate::reconcile::apply(app, &summary);
        pump(300);
    }

    /// Splits `pane`; returns the new pane.
    fn split(app: &Application, tid: TabId, pane: PaneId) -> PaneId {
        let before = app
            .workspace()
            .borrow()
            .tab(tid)
            .expect("tab")
            .layout
            .leaves();
        let summary = app
            .workspace()
            .borrow_mut()
            .split_pane(tid, pane, SplitDirection::Horizontal, None)
            .expect("a split");
        crate::reconcile::apply(app, &summary);
        pump(400);
        let after = app
            .workspace()
            .borrow()
            .tab(tid)
            .expect("tab")
            .layout
            .leaves();
        after
            .into_iter()
            .find(|p| !before.contains(p))
            .expect("a new pane")
    }

    /// Whether any snapshot row contains `needle`.
    fn shows(term: &TerminalWidget, needle: &str) -> bool {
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
        pump(300);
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
        pump(300);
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
        pump(400);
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
        pump(200);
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
        pump(200);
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
        pump(200);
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
        pump(200);
        assert_eq!(
            back.imp().refresh_count(),
            refreshes,
            "a background tab copied its snapshot"
        );
        activate(&app, wid, bg);
        assert!(back.imp().refresh_count() > refreshes);
        assert!(shows(&back, "line 1999"));
    }

    /// An idle program that set mode 2026 and never reset it: the frame
    /// stays frozen for one second, then what it wrote shows.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_stuck_hold_ends_after_a_second"]
    fn a_stuck_hold_ends_after_a_second() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        pump(200);
        term.process_output(b"\x1b[?2026h\r\nheld-back-text");
        term.imp().queue_draw_for_test();
        pump(100);
        assert!(term.imp().hold_active_for_test());
        assert!(!shows(&term, "held-back-text"), "drawn during the hold");
        pump(1300);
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
        pump(200);
        term.process_output(b"\x1b[?2026h");
        term.imp().queue_draw_for_test();
        pump(100);
        assert!(term.imp().hold_active_for_test());
        let painted = term.imp().frame.painted_fed.get();
        let refreshes = term.imp().refresh_count();
        term.process_output(b"\r\nheld-output");
        pump(100);
        assert!(
            term.imp().refresh_count() > refreshes,
            "the wake drew the held frame"
        );
        assert!(!shows(&term, "held-output"), "drawn during the hold");
        assert_eq!(
            term.imp().frame.painted_fed.get(),
            painted,
            "a held draw counted output it did not copy"
        );
        term.process_output(b"\x1b[?2026l");
        pump(100);
        assert!(!term.imp().hold_active_for_test());
        assert!(
            shows(&term, "held-output"),
            "the hold's end drew the output"
        );
        assert!(term.imp().frame.painted_fed.get() > painted);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh starting_a_selection_ends_the_hold"]
    fn starting_a_selection_ends_the_hold() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        pump(200);
        term.process_output(b"\x1b[?2026h\r\nlive-text");
        term.imp().queue_draw_for_test();
        pump(100);
        assert!(term.imp().hold_active_for_test());
        term.imp().begin_selection((0, 0), 1, false);
        assert!(
            !term.imp().hold_active_for_test(),
            "the user is looking at a frozen frame"
        );
        pump(100);
        assert!(shows(&term, "live-text"));
    }

    /// The scrollbar and the pointer shape follow the terminal once its
    /// output is drawn, without the wake reading the terminal.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh drawn_output_updates_the_scrollbar_and_pointer"]
    fn drawn_output_updates_the_scrollbar_and_pointer() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        pump(200);
        let lines: String = (0..200).map(|i| format!("\r\nline {i}")).collect();
        term.process_output(lines.as_bytes());
        pump(100);
        let adj = &term.imp().scroll_adjustment;
        assert!(adj.upper() >= 200.0, "the scrollbar missed the scrollback");
        assert_eq!(
            adj.value() + adj.page_size(),
            adj.upper(),
            "not at the bottom"
        );
        let da = term
            .imp()
            .drawing_area
            .borrow()
            .clone()
            .expect("drawing area");
        let cursor =
            |da: &gtk4::DrawingArea| da.cursor().and_then(|c| c.name()).map(|n| n.to_string());
        assert_eq!(cursor(&da).as_deref(), Some("text"));
        term.process_output(b"\x1b[?1000h");
        pump(100);
        assert_eq!(cursor(&da).as_deref(), Some("default"), "mouse tracking on");
        term.process_output(b"\x1b[?1000l");
        pump(100);
        assert_eq!(cursor(&da).as_deref(), Some("text"), "mouse tracking off");
    }

    /// Dragging the scrollbar is a user scroll, like the wheel: it ends the hold.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh dragging_the_scrollbar_ends_the_hold"]
    fn dragging_the_scrollbar_ends_the_hold() {
        let (app, _wid, tid) = seeded_app();
        let term = terminal(&app, tid, focused_pane(&app, tid));
        pump(200);
        let lines: String = (0..200).map(|i| format!("\r\nline {i}")).collect();
        term.process_output(lines.as_bytes());
        pump(100);
        term.process_output(b"\x1b[?2026h\r\nlive-text");
        term.imp().queue_draw_for_test();
        pump(100);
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
