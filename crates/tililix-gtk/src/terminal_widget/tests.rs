//! Terminal widget tests; display-gated ones run only through scripts/gtk-test.sh.

use super::*;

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
    if let Some(terminal) = widget.imp().terminal.borrow_mut().as_mut() {
        terminal.feed(b"hello");
    }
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
    if let Some(terminal) = widget.imp().terminal.borrow_mut().as_mut() {
        terminal.feed(b"alpha beta gamma");
    }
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
    if let Some(terminal) = widget.imp().terminal.borrow_mut().as_mut() {
        terminal.feed(b"alpha beta gamma");
    }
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
    if let Some(terminal) = widget.imp().terminal.borrow_mut().as_mut() {
        terminal.feed(b"one\r\ntwo\r\nthree");
    }
    let last_col = widget
        .imp()
        .terminal
        .borrow()
        .as_ref()
        .expect("terminal")
        .cols()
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
    if let Some(terminal) = widget.imp().terminal.borrow_mut().as_mut() {
        terminal.feed(b"alpha beta gamma");
    }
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
