//! Find card display tests; each runs alone through scripts/gtk-test.sh.

use super::visibility_tests::{
    activate, background_tab, focused_pane, pump, seeded_app, shows, split, terminal,
};
use super::*;
use crate::application::Application;
use gtk4::prelude::*;
use tililix_core::search::matches::{MatchSet, Nav};
use tililix_core::{PaneId, TabId};

/// Whether `card`'s entry holds the keyboard focus (its inner `GtkText` does).
fn entry_has_focus(card: &crate::find_card::FindCard) -> bool {
    card.entry.delegate().is_some_and(|d| d.has_focus())
}

/// A fresh window's focused pane, its card open with the entry focused.
fn open_card() -> (Application, TabId, TerminalWidget) {
    let (app, _wid, tid) = seeded_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    term.grab_focus();
    pump(100);
    term.open_find();
    assert!(
        pump_until(Duration::from_secs(2), || term
            .find_card_for_test()
            .is_some_and(|c| c.root.is_visible() && entry_has_focus(&c))),
        "the card opens with the keys"
    );
    (app, tid, term)
}

/// Prints `lines` through the pane's `cat` and waits until the last shows.
fn print_lines(term: &TerminalWidget, lines: &[String]) {
    let mut bytes = Vec::new();
    for line in lines {
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
    }
    term.send_bytes(&bytes);
    let last = lines.last().cloned().unwrap_or_default();
    assert!(
        pump_until(Duration::from_secs(10), || shows(term, &last)),
        "the output arrives"
    );
}

/// `n` lines `line 0`..; every `every`th one also says `needle`.
fn numbered(n: usize, every: usize) -> Vec<String> {
    (0..n)
        .map(|i| {
            if i % every == 0 {
                format!("line {i} needle")
            } else {
                format!("line {i}")
            }
        })
        .collect()
}

/// Types `query` in the card and pumps until the worker's answer for it is
/// complete.
fn search_for(term: &TerminalWidget, query: &str) {
    term.find_card_for_test()
        .expect("a card")
        .entry
        .set_text(query);
    assert!(
        pump_until(Duration::from_secs(10), || term.search_complete_for_test()),
        "the search completes"
    );
}

/// Find next and previous fall through to the program unless this pane's
/// card is open with a non-empty query.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh find_next_falls_through_when_card_closed"]
fn find_next_falls_through_when_card_closed() {
    let (app, _wid, tid) = seeded_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    assert!(!term.try_perform_action("terminal.find-next"), "no card");
    assert!(
        !term.try_perform_action("terminal.find-previous"),
        "no card"
    );
    term.open_find();
    assert!(pump_until(Duration::from_secs(2), || term.search_open_for_test()));
    assert!(
        !term.try_perform_action("terminal.find-next"),
        "empty query"
    );
    term.find_card_for_test()
        .expect("a card")
        .entry
        .set_text("x");
    pump(50);
    assert!(
        term.try_perform_action("terminal.find-next"),
        "open with a query"
    );
    assert!(term.try_perform_action("terminal.find-previous"));
    term.close_find();
    assert!(
        !term.try_perform_action("terminal.find-next"),
        "closed again"
    );
}

/// Closing the card stops and joins the pane's worker and clears its anchor.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh closing_the_card_stops_the_worker"]
fn closing_the_card_stops_the_worker() {
    let (_app, _tid, term) = open_card();
    print_lines(&term, &numbered(100, 10));
    search_for(&term, "needle");
    assert!(term.search_worker_running_for_test());
    let anchored = || {
        term.imp()
            .with_terminal(LockSite::Other, |t| t.row_anchor().is_some())
    };
    assert_eq!(anchored(), Some(true), "the worker tracks a row while open");
    term.close_find();
    assert!(!term.search_worker_running_for_test(), "stopped and joined");
    assert_eq!(anchored(), Some(false), "no anchor once closed");
    assert_eq!(term.search_counter_for_test(), "");
}

/// A post that lands after the card closed (an idle queued before the
/// close) changes nothing.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh posts_after_close_are_dropped"]
fn posts_after_close_are_dropped() {
    let (_app, _tid, term) = open_card();
    print_lines(&term, &numbered(50, 5));
    search_for(&term, "needle");
    let applied = term.search_applied_for_test();
    term.close_find();
    term.inject_search_update_for_test(MatchSet::from_matches(1, vec![], vec![], 0..0, false));
    pump(100);
    assert_eq!(term.search_applied_for_test(), applied, "dropped");
    term.imp().refresh_snapshot_blocking();
    assert!(term.imp().snapshot().visible_search().is_empty());
}

/// Ctrl+Shift+F's action opens the card top-end with the keys in its entry.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh find_opens_card_and_focuses_entry"]
fn find_opens_card_and_focuses_entry() {
    let (_app, _tid, term) = open_card();
    let card = term.find_card_for_test().expect("card");
    assert_eq!(
        (card.root.halign(), card.root.valign()),
        (gtk4::Align::End, gtk4::Align::Start)
    );
    let wrapper = term
        .parent()
        .and_downcast::<gtk4::Overlay>()
        .expect("the wrapper overlay");
    assert_eq!(
        card.root.parent().as_ref(),
        Some(wrapper.upcast_ref::<gtk4::Widget>())
    );
    assert!(
        !card.root.is_ancestor(&term),
        "a sibling, never inside the terminal"
    );
    assert!(!term.has_focus());
}

/// Ctrl+Shift+F with the card open selects its query; reopening shows the
/// last query without selecting it.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh find_while_open_selects_the_query"]
fn find_while_open_selects_the_query() {
    let (_app, _tid, term) = open_card();
    let card = term.find_card_for_test().expect("card");
    card.entry.set_text("abc");
    pump(50);
    assert_eq!(card.entry.selection_bounds(), None);
    assert!(term.try_perform_action("terminal.find"));
    assert!(pump_until(Duration::from_secs(2), || card
        .entry
        .selection_bounds()
        == Some((0, 3))));
}

/// Escape in the card closes it and the terminal gets the keys back; the
/// query survives for the next open.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh escape_closes_card_and_refocuses_terminal"]
fn escape_closes_card_and_refocuses_terminal() {
    use glib::translate::IntoGlib;
    let (_app, _tid, term) = open_card();
    let card = term.find_card_for_test().expect("card");
    card.entry.set_text("keep");
    pump(50);
    let handled = card.nav_keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gdk4::Key::Escape.into_glib(),
            &0u32,
            &gdk4::ModifierType::empty(),
        ],
    );
    assert!(handled, "Escape is the card's");
    assert!(
        pump_until(Duration::from_secs(2), || term.has_focus()),
        "the terminal has the keys"
    );
    assert!(!card.root.is_visible() && !term.search_open_for_test());
    term.open_find();
    assert!(pump_until(Duration::from_secs(2), || term.search_open_for_test()));
    let card = term.find_card_for_test().expect("card");
    assert_eq!(card.entry.text(), "keep");
}

/// Bound shortcuts typed in the card: find, next/previous and win/tab/pane
/// actions run; other terminal actions (zoom, emoji, copy) do not.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh card_runs_only_allow_listed_actions"]
fn card_runs_only_allow_listed_actions() {
    use glib::translate::IntoGlib;
    let (app, tid, term) = open_card();
    let card = term.find_card_for_test().expect("card");
    let press = |key: gdk4::Key, mods: gdk4::ModifierType| {
        card.keys
            .emit_by_name::<bool>("key-pressed", &[&key.into_glib(), &0u32, &mods])
    };
    let ctrl = gdk4::ModifierType::CONTROL_MASK;
    let ctrl_shift = ctrl | gdk4::ModifierType::SHIFT_MASK;
    assert!(!press(gdk4::Key::equal, ctrl), "zoom is not the card's");
    assert_eq!(term.imp().font_zoom.get(), tililix_core::FontZoom::DEFAULT);
    assert!(!press(gdk4::Key::period, ctrl), "Ctrl+. goes to the entry");
    assert!(!press(gdk4::Key::C, ctrl_shift), "copy goes to the entry");
    card.entry.set_text("x");
    pump(50);
    assert!(
        press(gdk4::Key::G, ctrl_shift),
        "Ctrl+Shift+G is Next everywhere"
    );
    assert!(press(gdk4::Key::H, ctrl_shift));
    let tabs = || app.workspace().borrow().windows()[0].tabs.len();
    let before = tabs();
    assert!(press(gdk4::Key::T, ctrl_shift), "win.new-tab runs");
    assert!(pump_until(Duration::from_secs(2), || tabs() == before + 1));
    let _ = tid;
}

/// Letters, Ctrl+D, Ctrl+C, Ctrl+., Return and Escape typed in the entry
/// (real X input) never reach the program.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh card_keys_never_reach_the_pty"]
fn card_keys_never_reach_the_pty() {
    use crate::test_display::{point_at, xdotool};
    let (_app, _tid, term) = open_card();
    let card = term.find_card_for_test().expect("card");
    let writes = term.capture_pty_writes();
    point_at(&card.entry);
    pump(100);
    assert!(
        entry_has_focus(&card),
        "precondition: the entry has the keys"
    );
    xdotool(&["key", "a", "b", "c", "ctrl+d", "ctrl+c", "ctrl+period"]);
    pump(300);
    xdotool(&["key", "Escape"]); // closes the entry's emoji chooser
    pump(300);
    point_at(&card.entry);
    xdotool(&["key", "Return", "Escape"]);
    pump(300);
    let mut sent = Vec::new();
    while let Ok(bytes) = writes.try_recv() {
        sent.extend(bytes);
    }
    assert_eq!(sent, b"", "nothing typed in the card reached the PTY");
    assert!(
        card.entry.text().starts_with("abc"),
        "the entry got the letters"
    );
}

/// Each copied frame builds its highlights from the latest results and its
/// own snapshot; closing the card clears them and leaves the view where the
/// search put it.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh closing_card_keeps_viewport_and_clears_highlights"]
fn closing_card_keeps_viewport_and_clears_highlights() {
    let (_app, _tid, term) = open_card();
    print_lines(&term, &numbered(200, 10));
    search_for(&term, "needle");
    for _ in 0..8 {
        assert!(term.find_nav(Nav::Next));
        pump(30);
    }
    term.imp().refresh_snapshot_blocking();
    assert!(
        !term.imp().snapshot().visible_search().is_empty(),
        "highlights drawn"
    );
    let offset = || {
        term.imp()
            .with_terminal(LockSite::Other, |t| t.scrollbar_state().1)
    };
    let before = offset();
    term.close_find();
    term.imp().refresh_snapshot_blocking();
    assert!(
        term.imp().snapshot().visible_search().is_empty(),
        "highlights cleared"
    );
    assert_eq!(offset(), before, "the view stays");
}

/// Entering the alternate screen with a search active selects nothing: the
/// counter shows "0/N" over its highlighted matches until Next selects one;
/// leaving it brings the primary screen's selection back.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh alternate_screen_counter_shows_0_of_n_until_next"]
fn alternate_screen_counter_shows_0_of_n_until_next() {
    let (_app, _tid, term) = open_card();
    print_lines(&term, &numbered(30, 10));
    search_for(&term, "needle");
    let primary = term.search_counter_for_test();
    assert!(
        primary.starts_with("1/"),
        "typing selected the newest primary match: {primary}"
    );
    // A full-screen program's screen, fed straight into the terminal.
    term.imp().with_terminal(LockSite::Other, |t| {
        t.feed(b"\x1b[?1049h\x1b[Hneedle one\r\nneedle two\r\n")
    });
    term.imp().search_poke();
    assert!(
        pump_until(Duration::from_secs(5), || term.search_counter_for_test()
            == "0/2"),
        "nothing selected on the alternate screen: {}",
        term.search_counter_for_test()
    );
    term.imp().refresh_snapshot_blocking();
    assert!(
        term.imp().snapshot().visible_search().len() >= 2,
        "both matches highlighted"
    );
    assert!(term.find_nav(Nav::Next));
    pump(50);
    assert_eq!(
        term.search_counter_for_test(),
        "1/2",
        "Next selects the newest"
    );
    term.imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"\x1b[?1049l"));
    term.imp().search_poke();
    assert!(
        pump_until(Duration::from_secs(5), || term.search_counter_for_test()
            == primary),
        "the primary selection comes back: {}",
        term.search_counter_for_test()
    );
}

/// Output while the view is scrolled up updates the count but never moves
/// the view.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh new_output_does_not_move_scrolled_view"]
fn new_output_does_not_move_scrolled_view() {
    let (_app, _tid, term) = open_card();
    print_lines(&term, &numbered(200, 10));
    // Typing jumps to the newest match, at the bottom; then the user scrolls up.
    search_for(&term, "needle");
    term.scroll_adjustment().set_value(10.0);
    pump(50);
    let offset = || {
        term.imp()
            .with_terminal(LockSite::Other, |t| t.scrollbar_state().1)
    };
    let before = offset();
    let counter = term.search_counter_for_test();
    // Not `print_lines`: it waits for the text in the view, which stays up.
    let more: String = (200..260).map(|i| format!("more {i} needle\n")).collect();
    term.send_bytes(more.as_bytes());
    assert!(
        pump_until(Duration::from_secs(10), || term.search_complete_for_test()
            && term.search_counter_for_test() != counter),
        "the output wake poked the worker"
    );
    assert_eq!(offset(), before, "the view stayed");
}

/// A resize pokes the worker, which starts a new copy.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_resize_pokes_the_search"]
fn a_resize_pokes_the_search() {
    let (app, _tid, term) = open_card();
    print_lines(&term, &numbered(50, 5));
    search_for(&term, "needle");
    let epoch = term.search_epoch_for_test();
    let window = app
        .window_widget(app.workspace().borrow().windows()[0].id)
        .expect("window");
    window.set_default_size(700, 500);
    assert!(
        pump_until(Duration::from_secs(5), || term.search_complete_for_test()
            && term.search_epoch_for_test() != epoch),
        "the resize restarted the copy"
    );
}

/// A pane in a background tab sends no output pokes; revealing it sends one.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_hidden_pane_sends_no_output_to_its_worker"]
fn a_hidden_pane_sends_no_output_to_its_worker() {
    let (app, wid, tid) = seeded_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    term.grab_focus();
    term.open_find();
    assert!(pump_until(Duration::from_secs(2), || term.search_open_for_test()));
    search_for(&term, "absent");
    let other = background_tab(&app, wid, tid);
    activate(&app, wid, other);
    let pokes = term.search_pokes_for_test();
    term.send_bytes(b"hidden output\n");
    pump(500);
    assert_eq!(term.search_pokes_for_test(), pokes, "no poke while hidden");
    activate(&app, wid, tid);
    assert!(
        pump_until(Duration::from_secs(2), || term.search_pokes_for_test()
            == pokes + 1),
        "one poke on reveal"
    );
}

/// With the keys in the card the pane looks focused, its cursor is hollow,
/// and its output is drawn at once (never paced).
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh card_focus_keeps_pane_unfaded_with_hollow_cursor"]
fn card_focus_keeps_pane_unfaded_with_hollow_cursor() {
    let (app, _tid, term) = open_card();
    term.imp().queue_draw();
    pump(100);
    let params = term.last_frame_params().expect("a frame");
    assert!(params.focused);
    assert_eq!(params.unfocused.transparency, 0.0);
    assert_eq!(
        params.cursor_style,
        tililix_render::types::CursorStyle::Hollow
    );
    let window = app
        .window_widget(app.workspace().borrow().windows()[0].id)
        .expect("window");
    print_lines(&term, &["live".to_string()]);
    assert!(
        !window.tracks_paced_pane_for_test(&term),
        "card-focused output is not paced"
    );
}

/// Only real user scrolls bump the epoch: the scrollbar, the wheel, typing;
/// syncing the adjustment from the terminal does not.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh user_scroll_bumps_the_epoch_and_programmatic_sync_does_not"]
fn user_scroll_bumps_the_epoch_and_programmatic_sync_does_not() {
    let (app, _wid, tid) = seeded_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    print_lines(&term, &numbered(200, 1000));
    let epoch = || term.user_scroll_epoch_for_test();
    let e0 = epoch();
    term.sync_scroll_adjustment();
    assert_eq!(epoch(), e0, "programmatic");
    term.scroll_adjustment().set_value(10.0);
    assert_eq!(epoch(), e0 + 1, "scrollbar");
    term.imp()
        .on_wheel(1.0, (10.0, 10.0), gdk4::ModifierType::empty());
    assert_eq!(epoch(), e0 + 2, "wheel");
    term.imp().on_typing();
    assert_eq!(epoch(), e0 + 3, "typing snaps to the bottom");
}

/// Opening, typing in and closing the card leave the grid's size alone.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh opening_card_does_not_resize_the_grid"]
fn opening_card_does_not_resize_the_grid() {
    let (app, _wid, tid) = seeded_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    pump(200);
    let grid = || {
        term.imp()
            .with_terminal(LockSite::Other, |t| (t.rows(), t.cols()))
    };
    let before = grid();
    term.open_find();
    assert!(pump_until(Duration::from_secs(2), || term.search_open_for_test()));
    term.find_card_for_test()
        .expect("card")
        .entry
        .set_text("abc");
    pump(300);
    assert_eq!(grid(), before);
    term.close_find();
    pump(200);
    assert_eq!(grid(), before);
}

/// The card sits below the pane header and left of a shown scrollbar.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh card_margins_clear_the_header_and_scrollbar"]
fn card_margins_clear_the_header_and_scrollbar() {
    let (app, tid, term) = open_card();
    let card = term.find_card_for_test().expect("card");
    assert_eq!(
        (card.root.margin_top(), card.root.margin_end()),
        (crate::find_card::CARD_GAP, crate::find_card::CARD_GAP),
        "one pane, no scrollback"
    );
    print_lines(&term, &numbered(200, 1000));
    pump(200);
    assert!(card.root.margin_end() > 0, "a scrollbar shows");
    let _second = split(&app, tid, focused_pane(&app, tid));
    let card = term.find_card_for_test().expect("card");
    assert!(card.root.margin_top() >= 26, "below the header");
}

/// A real drag on the card's background: the card follows the pointer
/// steadily (each step further left, never back), stays inside the pane, and
/// snaps to the nearest corner on release.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh card_drag_snaps_to_nearest_corner"]
fn card_drag_snaps_to_nearest_corner() {
    use crate::test_display::{point_at_xy, xdotool};
    let (_app, _tid, term) = open_card();
    let card = term.find_card_for_test().expect("card");
    let wrapper = term.parent().expect("wrapper");
    let overlay = wrapper.downcast_ref::<gtk4::Overlay>().expect("overlay");
    // The counter: neither the entry nor a button claims its press.
    card.entry.set_text("zzz");
    assert!(
        pump_until(Duration::from_secs(5), || card.counter.is_visible()),
        "the counter shows"
    );
    pump(50);
    point_at_xy(
        &card.counter,
        f64::from(card.counter.width()) / 2.0,
        f64::from(card.counter.height()) / 2.0,
    );
    pump(50);
    xdotool(&["mousedown", "1"]);
    pump(50);
    let mut xs = Vec::new();
    for _ in 0..12 {
        xdotool(&["mousemove_relative", "--", "-25", "0"]);
        pump(40);
        let at = card
            .child_position(overlay, card.root.upcast_ref())
            .expect("follows the pointer");
        xs.push(at.x());
    }
    let down = wrapper.height() * 3 / 4;
    xdotool(&["mousemove_relative", "--", "0", &down.to_string()]);
    pump(40);
    let low = card
        .child_position(overlay, card.root.upcast_ref())
        .expect("still dragging");
    assert!(
        low.y() + low.height() <= wrapper.height(),
        "kept inside the pane"
    );
    xdotool(&["mouseup", "1"]);
    pump(100);
    assert!(
        xs.windows(2).all(|w| w[1] < w[0]),
        "each pointer step moves the card left, never back: {xs:?}"
    );
    let moved = xs[0] - xs[xs.len() - 1];
    assert!(
        (270..=330).contains(&moved),
        "it followed 300 px of pointer: {xs:?}"
    );
    assert_eq!(
        (card.root.halign(), card.root.valign()),
        (gtk4::Align::Start, gtk4::Align::End),
        "snapped to the bottom-start corner"
    );
    assert!(
        card.child_position(overlay, card.root.upcast_ref())
            .is_none(),
        "placed by aligns again"
    );
}

/// Drags `term`'s card to the bottom-start corner.
fn drag_to_bottom_start(term: &TerminalWidget) {
    let card = term.find_card_for_test().expect("card");
    let wrapper = term.parent().expect("wrapper");
    let (w, h) = (f64::from(wrapper.width()), f64::from(wrapper.height()));
    card.drag
        .emit_by_name::<()>("drag-begin", &[&5.0f64, &5.0f64]);
    card.drag
        .emit_by_name::<()>("drag-end", &[&(-w * 0.8), &(h * 0.8)]);
}

/// The pane keeps its corner and query through close, reopen and a move to
/// another window.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh corner_survives_close_reopen_and_pane_move"]
fn corner_survives_close_reopen_and_pane_move() {
    let (app, tid, first_term) = open_card();
    first_term.close_find();
    let moved = split(&app, tid, focused_pane(&app, tid));
    let term = terminal(&app, tid, moved);
    term.grab_focus();
    pump(100);
    term.open_find();
    assert!(pump_until(Duration::from_secs(2), || term.search_open_for_test()));
    term.find_card_for_test()
        .expect("card")
        .entry
        .set_text("kept");
    drag_to_bottom_start(&term);
    let bottom_start = (gtk4::Align::Start, gtk4::Align::End);
    let aligns = |t: &TerminalWidget| {
        let c = t.find_card_for_test().expect("card");
        (c.root.halign(), c.root.valign())
    };
    term.close_find();
    term.open_find();
    assert!(pump_until(Duration::from_secs(2), || term.search_open_for_test()));
    assert_eq!(aligns(&term), bottom_start, "reopened in its corner");

    let torn = app
        .workspace()
        .borrow_mut()
        .tear_off_pane_to_new_window(tid, moved)
        .expect("tear-off");
    crate::reconcile::apply(&app, &torn);
    pump(400);
    let (_, new_tid) = app
        .workspace()
        .borrow()
        .locate_pane(moved)
        .expect("lives on");
    let term = terminal(&app, new_tid, moved);
    let card = term.find_card_for_test().expect("a rebuilt card");
    assert!(card.root.is_visible(), "still open");
    assert_eq!(card.entry.text(), "kept");
    assert_eq!(aligns(&term), bottom_start, "same corner in the new window");
}

/// A pane torn off with its card open keeps its worker and its results, and
/// its new window's output still reaches the worker. The torn-off pane is the
/// first one, which runs `cat` (a split runs the user's shell). Its new window
/// has another size, so the copy restarts: the count, not the epoch, is kept.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_moved_pane_keeps_its_worker_and_results"]
fn a_moved_pane_keeps_its_worker_and_results() {
    let (app, _wid, tid) = seeded_app();
    let moved = focused_pane(&app, tid);
    let term = terminal(&app, tid, moved);
    let _other = split(&app, tid, moved);
    term.grab_focus();
    pump(100);
    term.open_find();
    assert!(pump_until(Duration::from_secs(2), || term.search_open_for_test()));
    print_lines(&term, &numbered(40, 4));
    search_for(&term, "needle");
    let total = |t: &TerminalWidget| {
        let counter = t.search_counter_for_test();
        counter.split_once('/').map(|(_, n)| n.to_owned())
    };
    let before = total(&term);
    assert_eq!(before.as_deref(), Some("10"));
    let torn = app
        .workspace()
        .borrow_mut()
        .tear_off_pane_to_new_window(tid, moved)
        .expect("tear-off");
    crate::reconcile::apply(&app, &torn);
    assert_eq!(
        total(&term),
        before,
        "the rebuilt card shows the kept results"
    );
    pump(400);
    let (_, new_tid) = app
        .workspace()
        .borrow()
        .locate_pane(moved)
        .expect("lives on");
    let term = terminal(&app, new_tid, moved);
    assert!(term.search_worker_running_for_test(), "the same worker");
    assert!(
        pump_until(Duration::from_secs(5), || term.search_complete_for_test()
            && total(&term) == before),
        "the same results: {}",
        term.search_counter_for_test()
    );
    print_lines(&term, &["one more needle".to_string()]);
    assert!(
        pump_until(Duration::from_secs(5), || term.search_complete_for_test()
            && total(&term).as_deref() == Some("11")),
        "the new window's output reaches the worker: {}",
        term.search_counter_for_test()
    );
}

/// Writes `lines` straight into `term`'s terminal, without a round trip
/// through its program, and pokes an open search.
fn feed_lines(term: &TerminalWidget, lines: &[String]) {
    let mut bytes = Vec::new();
    for line in lines {
        bytes.extend_from_slice(line.as_bytes());
        bytes.extend_from_slice(b"\r\n");
    }
    term.imp()
        .with_terminal(LockSite::Other, |t| t.feed(&bytes));
    term.imp().search_poke();
}

/// `split`, the new pane running `cat` like the seeded one. A split runs the
/// default profile's shell, the user's own: its start-up output (a banner, a
/// prompt redrawing its line) lands whenever the shell gets there, possibly
/// over lines a test wrote.
fn quiet_split(app: &Application, tid: TabId, pane: PaneId) -> PaneId {
    let mut config = app.config();
    let profile = config.default_profile.clone();
    config.profiles.entry(profile).or_default().shell = "cat".into();
    app.set_config_for_test(config);
    split(app, tid, pane)
}

/// Two panes of one window, each with its card open, search on their own
/// workers: each completes with its own count, and closing one leaves the
/// other running.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh two_panes_search_independently"]
fn two_panes_search_independently() {
    let (app, _wid, tid) = seeded_app();
    let first = focused_pane(&app, tid);
    let second = quiet_split(&app, tid, first);
    let panes = [terminal(&app, tid, first), terminal(&app, tid, second)];
    for (term, every) in panes.iter().zip([3, 7]) {
        feed_lines(term, &numbered(5000, every));
        term.grab_focus();
        term.open_find();
        assert!(pump_until(Duration::from_secs(2), || term.search_open_for_test()));
        term.find_card_for_test()
            .expect("card")
            .entry
            .set_text("needle");
    }
    assert!(pump_until(Duration::from_secs(10), || panes
        .iter()
        .all(|p| p.search_complete_for_test())));
    let counts: Vec<String> = panes.iter().map(|p| p.search_counter_for_test()).collect();
    assert!(counts[0].ends_with("/1667"), "{counts:?}");
    assert!(counts[1].ends_with("/715"), "{counts:?}");
    panes[0].close_find();
    assert!(
        panes[1].search_worker_running_for_test(),
        "the other pane's worker runs on"
    );
    feed_lines(&panes[1], &["late needle".to_string()]);
    assert!(pump_until(Duration::from_secs(5), || panes[1]
        .search_counter_for_test()
        .ends_with("/716")));
}

/// While the card is open and the scrollback is longer than the view, the
/// strip beside the scrollbar shows one tick per mark bucket, once the count
/// has held still.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh scrollbar_marks_follow_matches"]
fn scrollbar_marks_follow_matches() {
    let (_app, _tid, term) = open_card();
    print_lines(&term, &numbered(300, 30));
    search_for(&term, "needle");
    assert!(
        pump_until(Duration::from_secs(5), || term
            .search_marks_for_test()
            .len()
            >= 5),
        "marks after the count held still"
    );
    let marks = term.search_marks_for_test();
    assert!(
        marks.windows(2).all(|w| w[0] < w[1]),
        "sorted, unique pixel rows"
    );
    let strip = term.imp().search.marks.borrow().clone().expect("strip");
    assert!(strip.is_visible() && !strip.can_target());
    term.close_find();
    assert!(!strip.is_visible());
}

/// Opening, typing, stepping, reopening and closing never change the
/// terminal's selection or the PRIMARY selection.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh search_leaves_selection_and_primary_untouched"]
fn search_leaves_selection_and_primary_untouched() {
    let (app, _wid, tid) = seeded_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    print_lines(&term, &numbered(100, 7));
    term.imp().set_selection((0, 0), (0, 4));
    let selected = term.imp().selection_text();
    assert!(selected.is_some(), "a selection to keep");
    let primary = term.display().primary_clipboard();
    primary.set_text("keep");
    let changes = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = changes.clone();
    primary.connect_changed(move |_| counted.set(counted.get() + 1));
    term.grab_focus();
    term.open_find();
    assert!(pump_until(Duration::from_secs(2), || term.search_open_for_test()));
    search_for(&term, "needle");
    for _ in 0..3 {
        term.find_nav(Nav::Next);
        pump(100);
    }
    term.close_find();
    term.open_find();
    pump(300);
    term.close_find();
    pump(100);
    // The view may have moved to a match, so compare the text, not viewport rows.
    assert_eq!(term.imp().selection_text(), selected, "selection kept");
    assert_eq!(changes.get(), 0, "PRIMARY untouched");
}

/// The card wears its own pane's scheme as a popover would, and follows a
/// scheme change.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh the_card_follows_its_pane_s_scheme"]
fn the_card_follows_its_pane_s_scheme() {
    let (_app, _tid, term) = open_card();
    let schemes = tililix_core::color_scheme::bundled_color_schemes();
    let mut names: Vec<&String> = schemes.keys().collect();
    names.sort();
    let (a, b) = (&schemes[names[0]], &schemes[names[names.len() - 1]]);
    assert_ne!(a.background, b.background, "two different schemes");
    let card = term.find_card_for_test().expect("card");
    let raised = |s: &tililix_core::ColorScheme| {
        crate::scoped_css::rgb(crate::application::scheme_ui_text(s).0.raised)
    };
    for scheme in [a, b] {
        term.apply_profile_scheme(scheme);
        let style = term.imp().search.style.get().expect("a card style");
        assert!(card.root.has_css_class(style.class()));
        let css = style.css();
        assert!(
            css.contains(&format!("background-color: {};", raised(scheme))),
            "{} wears {}: {css}",
            style.class(),
            scheme.name
        );
    }
}

/// A relayout that unparents the focused card (a sibling pane closing) gives
/// the keys back to the card's entry, never to the terminal.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh closing_a_sibling_pane_keeps_the_keys_in_the_card"]
fn closing_a_sibling_pane_keeps_the_keys_in_the_card() {
    let (app, _wid, tid) = seeded_app();
    let first = focused_pane(&app, tid);
    let second = split(&app, tid, first);
    let tab = app.tab_widget(tid).expect("tab widget");
    tab.request_focus(first);
    pump(200);
    let term = terminal(&app, tid, first);
    term.open_find();
    assert!(
        pump_until(Duration::from_secs(2), || term
            .find_card_for_test()
            .is_some_and(|c| c.root.is_visible() && entry_has_focus(&c))),
        "the card opens with the keys"
    );
    tab.close_pane(second);
    pump(400);
    let card = term.find_card_for_test().expect("card");
    assert!(
        pump_until(Duration::from_secs(2), || entry_has_focus(&card)),
        "the card's entry has the keys again"
    );
    assert!(!term.has_focus(), "not the terminal");
}

/// "Find…" from the menu with the card open focuses the entry without
/// selecting the query (a selection would claim PRIMARY); only the key
/// selects it.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh find_from_the_menu_never_selects_the_query"]
fn find_from_the_menu_never_selects_the_query() {
    let (_app, _tid, term) = open_card();
    let card = term.find_card_for_test().expect("card");
    card.entry.set_text("abc");
    pump(50);
    term.activate_action("terminal.find", None)
        .expect("the tab's terminal.find");
    pump(200);
    assert!(entry_has_focus(&card), "the entry has the keys");
    assert_eq!(card.entry.selection_bounds(), None, "nothing selected");
}

/// At each corner the card's border box rests exactly one gap from the
/// usable area: the pane minus the header strip and a shown scrollbar.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh the_card_rests_one_gap_from_the_usable_area"]
fn the_card_rests_one_gap_from_the_usable_area() {
    let (_app, _tid, term) = open_card();
    let gap = crate::find_card::CARD_GAP as f32;
    let check = |scrollbar_shown: bool| {
        let card = term.find_card_for_test().expect("card");
        let wrapper = term.parent().expect("wrapper");
        let (w, h) = (wrapper.width() as f32, wrapper.height() as f32);
        let scrollbar = term
            .imp()
            .scrollbar_widget
            .borrow()
            .as_ref()
            .and_then(glib::WeakRef::upgrade)
            .filter(|s| s.get_visible())
            .map_or(0.0, |s| s.width() as f32);
        assert_eq!(
            scrollbar > 0.0,
            scrollbar_shown,
            "precondition: the scrollbar"
        );
        let top = term.imp().search.top_inset.get() as f32;
        for (fx, fy, name) in [
            (0.1, 0.1, "top-start"),
            (0.9, 0.1, "top-end"),
            (0.1, 0.9, "bottom-start"),
            (0.9, 0.9, "bottom-end"),
        ] {
            term.imp()
                .on_card_event(crate::find_card::CardEvent::Dropped {
                    centre: (f64::from(w * fx), f64::from(h * fy)),
                    pane: (f64::from(w), f64::from(h)),
                });
            pump(100);
            let b = card.root.compute_bounds(&wrapper).expect("card bounds");
            if fx < 0.5 {
                assert_eq!(b.x(), gap, "{name}: start");
            } else {
                assert_eq!(w - scrollbar - (b.x() + b.width()), gap, "{name}: end");
            }
            if fy < 0.5 {
                assert_eq!(b.y() - top, gap, "{name}: top");
            } else {
                assert_eq!(h - (b.y() + b.height()), gap, "{name}: bottom");
            }
        }
    };
    check(false);
    print_lines(&term, &numbered(200, 1000));
    pump(200);
    check(true);
}

/// In a pane narrower than the card's natural width the card shrinks to fit
/// inside its margins, its entry never under 8 characters; in a wide pane it
/// keeps one width as the count changes.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh the_card_fits_a_narrow_pane"]
fn the_card_fits_a_narrow_pane() {
    let (app, tid, term) = open_card();
    let card = term.find_card_for_test().expect("card");
    card.entry.set_text("zzz");
    pump(100);
    card.set_counter("999/9999", false, "");
    pump(100);
    let wide = card.root.width();
    let gap = crate::find_card::CARD_GAP;
    let smallest = wide - card.entry.width() + card.entry_floor();
    // A split, then a window sized so this pane is narrower than the card's
    // full width but wide enough for its 8-character minimum.
    let pane = focused_pane(&app, tid);
    let others = [split(&app, tid, pane)];
    let wrapper_width = || term.parent().map_or(0, |w| w.width());
    let window = app
        .window_widget(app.workspace().borrow().windows()[0].id)
        .expect("window");
    let target = smallest + 2 * gap + 12;
    assert!(target < wide + 2 * gap, "room to test: {smallest} {wide}");
    let excess = wrapper_width() - target;
    window.set_default_size(window.width() - 2 * excess, window.height());
    assert!(
        pump_until(Duration::from_secs(3), || {
            let w = wrapper_width();
            w > 0 && w < wide + 2 * gap && w >= smallest + 2 * gap
        }),
        "the pane is narrower than the card's margin box: {} for {wide} (smallest {smallest})",
        wrapper_width()
    );
    pump(200);
    let wrapper = term.parent().expect("wrapper");
    let w = wrapper.width() as f32;
    let gap = gap as f32;
    let b = card.root.compute_bounds(&wrapper).expect("card bounds");
    assert!(b.x() >= gap, "inside the start margin: {b:?} in {w}");
    assert!(
        b.x() + b.width() <= w - gap,
        "inside the end margin: {b:?} in {w}"
    );
    assert!(
        card.entry.width() >= card.entry_floor(),
        "at least 8 characters"
    );
    let tab = app.tab_widget(tid).expect("tab");
    for other in others {
        tab.close_pane(other);
        pump(300);
    }
    window.set_default_size(1200, 600);
    assert!(
        pump_until(Duration::from_secs(3), || wrapper_width() > wide),
        "the pane is wide again"
    );
    pump(200);
    let mut widths = Vec::new();
    for label in ["1/10", "999/9999"] {
        card.set_counter(label, false, "");
        pump(100);
        let entry = card.entry.compute_bounds(&card.root).expect("entry bounds");
        let counter = card
            .counter
            .compute_bounds(&card.root)
            .expect("counter bounds");
        assert_eq!(
            counter.x(),
            entry.x()
                + entry.width()
                + (crate::find_card::CARD_SPACING + crate::find_card::COUNTER_MARGIN) as f32
        );
        widths.push(card.root.width());
    }
    assert_eq!(widths[0], widths[1], "one width in a wide pane");
    assert_eq!(widths[0], wide, "the full width again");
}
