//! Terminal widget tests; display-gated ones run only through scripts/gtk-test.sh.

use super::*;
use gtk4::prelude::AdjustmentExt;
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
