//! Find card display tests; each runs alone through scripts/gtk-test.sh.

use super::visibility_tests::{
    activate, background_tab, focused_pane, seeded_search_app, shows, split, terminal,
};
use super::*;
use crate::application::Application;
use gtk4::prelude::*;
use std::sync::Arc;
use tililix_core::search::matches::{MatchSet, Nav};
use tililix_core::search::progress::Progress;
use tililix_core::{PaneId, TabId};
use tililix_engine::engine::ViewScroll;
use tililix_engine::storage::ScreenKey;
use tililix_term::maintainer::{Event, MatchesUpdate, ProgressUpdate};

/// Whether `card`'s entry holds the keyboard focus (its inner `GtkText` does).
fn entry_has_focus(card: &crate::find_card::FindCard) -> bool {
    card.entry.delegate().is_some_and(|d| d.has_focus())
}

/// A fresh window's focused pane, its card open with the entry focused.
fn open_card() -> (Application, TabId, TerminalWidget) {
    let (app, _wid, tid) = seeded_search_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    term.grab_focus();
    wait_for("the pane never got the keys", || term.has_focus());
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
    let (app, _wid, tid) = seeded_search_app();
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
    drain_idle();
    wait_for("open with a query", || {
        term.try_perform_action("terminal.find-next")
    });
    assert!(term.try_perform_action("terminal.find-previous"));
    term.close_find();
    assert!(
        !term.try_perform_action("terminal.find-next"),
        "closed again"
    );
}

/// Every pane has its maintainer from the start, with no card open.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh maintainer_exists_without_a_card"]
fn maintainer_exists_without_a_card() {
    let (app, _wid, tid) = seeded_search_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    assert!(!term.search_open_for_test(), "no card");
    assert!(
        term.search_maintainer_running_for_test(),
        "yet a maintainer"
    );
    assert_eq!(term.search_counter_for_test(), "");
}

/// Closing the card keeps the pane's copy; reopening answers the last query
/// from it, without reading the terminal again.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh closing_the_card_keeps_the_copy_and_reopening_answers_at_once"]
fn closing_the_card_keeps_the_copy_and_reopening_answers_at_once() {
    let (_app, _tid, term) = open_card();
    print_lines(&term, &numbered(100, 10));
    search_for(&term, "needle");
    let counter = term.search_counter_for_test();
    assert!(counter.ends_with("/10"), "{counter}");
    wait_for("the copy never settled", || term.search_settled_for_test());
    let read = term.search_stats_for_test().lines_read;
    term.close_find();
    assert!(term.search_maintainer_running_for_test(), "the copy stays");
    assert_eq!(term.search_counter_for_test(), "", "no counter closed");
    term.open_find();
    wait_for("the card never reopened", || term.search_open_for_test());
    wait_for("the last query was not answered", || {
        term.search_counter_for_test() == counter
    });
    assert_eq!(
        term.search_stats_for_test().lines_read,
        read,
        "answered from the copy, not from the terminal"
    );
}

/// Dropping a pane joins its maintainer: nothing keeps the terminal alive.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh dispose_joins_the_maintainer"]
fn dispose_joins_the_maintainer() {
    crate::test_display::init_test_display();
    TerminalWidget::start_maintainers_for_test();
    let launch = tililix_pty::Launch::command(&["cat".into()], std::path::Path::new("/"))
        .expect("cat is on PATH");
    set_pending_launch(launch, None);
    let widget = TerminalWidget::new();
    let shared = widget.imp().shared_for_test().expect("a terminal");
    wait_for("no maintainer", || {
        widget.search_maintainer_running_for_test()
    });
    assert!(std::sync::Arc::strong_count(&shared) > 1, "threads hold it");
    drop(widget);
    drain_idle();
    assert_eq!(
        std::sync::Arc::strong_count(&shared),
        1,
        "the maintainer's thread was joined"
    );
}

/// A post that lands after the card closed (an idle queued before the
/// close) changes nothing.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh posts_after_close_are_dropped"]
fn posts_after_close_are_dropped() {
    let (_app, _tid, term) = open_card();
    print_lines(&term, &numbered(50, 5));
    search_for(&term, "needle");
    let generation = term.search_generation_for_test();
    term.close_find();
    term.inject_search_event_for_test(Event::Matches(MatchesUpdate {
        generation,
        matches: Arc::new(MatchSet::new()),
        content: 0,
        screen: ScreenKey::Primary,
    }));
    drain_idle();
    assert!(term.imp().search.latest.borrow().is_none(), "dropped");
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
    drain_idle();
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
    drain_idle();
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
    drain_idle();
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
    wait_for("the entry never got the keys", || entry_has_focus(&card));
    assert!(
        entry_has_focus(&card),
        "precondition: the entry has the keys"
    );
    // The entry's input method takes keys only after GTK saw the focus arrive, with no signal
    // to wait on: probe with `a` until one lands, then clear it.
    let mut last = None::<Instant>;
    wait_for("the entry never took a key", || {
        if card.entry.text().is_empty()
            && last.is_none_or(|at| at.elapsed() > Duration::from_millis(300))
        {
            xdotool(&["key", "a"]);
            last = Some(Instant::now());
        }
        !card.entry.text().is_empty()
    });
    card.entry.set_text("");
    xdotool(&["key", "a", "b", "c", "ctrl+d", "ctrl+c", "ctrl+period"]);
    wait_for("the entry never got the letters", || {
        card.entry.text().starts_with("abc")
    });
    // The emoji chooser is a popover child of the entry or of its inner text.
    let chooser_focused = || {
        let inner = card.entry.delegate().map(|d| d.upcast::<gtk4::Widget>());
        std::iter::once(card.entry.clone().upcast::<gtk4::Widget>())
            .chain(inner)
            .any(|owner| {
                std::iter::successors(owner.first_child(), gtk4::Widget::next_sibling).any(
                    |child| {
                        child.is::<gtk4::Popover>()
                            && child.is_mapped()
                            && child.state_flags().contains(gtk4::StateFlags::FOCUS_WITHIN)
                    },
                )
            })
    };
    // Escape goes to the chooser only once it has the focus; sooner it would close the card.
    wait_for("the emoji chooser never took the focus", chooser_focused);
    xdotool(&["key", "Escape"]);
    // A frame-count wait: the keys travel through X into GTK; none may reach the PTY.
    wait_frames(&term, 8);
    point_at(&card.entry);
    xdotool(&["key", "Return", "Escape"]);
    wait_frames(&term, 8);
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

/// One card over 200 lines, through what a long session does to it, one
/// claim at a time: output while scrolled up, a full-screen program, closing.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_session_keeps_the_view_through_output_the_alternate_screen_and_close"]
fn a_session_keeps_the_view_through_output_the_alternate_screen_and_close() {
    let (_app, _tid, term) = open_card();
    print_lines(&term, &numbered(200, 10));
    search_for(&term, "needle");
    let typed = term.search_counter_for_test();
    assert!(
        typed.starts_with("1/"),
        "typing selected the newest primary match: {typed}"
    );
    let offset = || Some(term.imp().viewport_for_test().1);

    // Output while the view is scrolled up updates the count but never moves
    // the view. Typing jumped to the newest match, at the bottom; then the
    // user scrolls up.
    term.scroll_adjustment().set_value(10.0);
    drain_idle();
    let (before, counter) = (offset(), term.search_counter_for_test());
    // Not `print_lines`: it waits for the text in the view, which stays up.
    let more: String = (200..260).map(|i| format!("more {i} needle\n")).collect();
    term.send_bytes(more.as_bytes());
    // All 60 lines, not just the first to arrive: the counter's total is
    // the 20 matches before plus the 60 new ones.
    assert!(
        pump_until(Duration::from_secs(10), || term.search_complete_for_test()
            && term.search_counter_for_test().ends_with("/80")),
        "the output wake poked the worker: {} after {counter}",
        term.search_counter_for_test()
    );
    assert_eq!(offset(), before, "the view stayed");

    // Entering the alternate screen with a search active selects nothing: the
    // counter shows "0/N" over its highlighted matches until Next selects
    // one; leaving it brings the primary screen's selection back.
    let primary = term.search_counter_for_test();
    // Line 190's match, the 61st newest: output never drops the selection.
    assert_eq!(primary, "61/80", "the selection outlived the output");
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
    wait_for("Next never selected the newest", || {
        term.search_counter_for_test() == "1/2"
    });
    term.imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"\x1b[?1049l"));
    term.imp().search_poke();
    assert!(
        pump_until(Duration::from_secs(5), || term.search_counter_for_test()
            == primary),
        "the primary selection comes back: {}",
        term.search_counter_for_test()
    );

    // Each copied frame builds its highlights from the latest results and its
    // own snapshot; closing the card clears them and leaves the view where
    // the search put it.
    for _ in 0..8 {
        assert!(term.find_nav(Nav::Next));
        drain_idle();
    }
    term.imp().refresh_snapshot_blocking();
    assert!(
        !term.imp().snapshot().visible_search().is_empty(),
        "highlights drawn"
    );
    let before = offset();
    term.close_find();
    term.imp().refresh_snapshot_blocking();
    assert!(
        term.imp().snapshot().visible_search().is_empty(),
        "highlights cleared"
    );
    assert_eq!(offset(), before, "closing leaves the view");
}

/// The number of matches a counter shows, and whether it carries the plus: "3/120+" is
/// (120, true).
fn counted(counter: &str) -> Option<(usize, bool)> {
    let (_, total) = counter.split_once('/')?;
    let partial = total.ends_with('+');
    let digits: String = total.chars().filter(char::is_ascii_digit).collect();
    Some((digits.parse().ok()?, partial))
}

/// After a resize the card finds matches in the reflowed rows, ends exact, and the highlights
/// of the view still sit on the cells that spell the needle.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh reflow_the_card_follows_the_reflow"]
fn reflow_the_card_follows_the_reflow() {
    let (_app, _tid, term) = open_card();
    let text: String = (0..30_000)
        .map(|i| {
            if i % 30 == 0 {
                format!("line {i} needle\r\n")
            } else {
                format!("line {i}\r\n")
            }
        })
        .collect();
    term.imp()
        .with_terminal(LockSite::Other, |t| t.feed(text.as_bytes()))
        .expect("the terminal");
    term.imp()
        .resize_terminal_and_copy(|t| t.resize(24, 10).map(drop))
        .expect("the lock")
        .expect("resize");
    term.imp().search_poke();
    term.find_card_for_test()
        .expect("a card")
        .entry
        .set_text("needle");
    // The count is exact at the end, and never carries a plus for being incomplete.
    assert!(
        pump_until(WAIT, || {
            let counter = term.search_counter_for_test();
            assert!(!counter.ends_with('+'), "{counter}");
            term.search_complete_for_test()
        }),
        "the search never completed"
    );
    let total = counted(&term.search_counter_for_test()).map(|(n, _)| n);
    assert_eq!(total, Some(1_000), "an exact count at the end");
    // The top of the history, at the new width.
    term.imp().scroll_viewport(ViewScroll::Top);
    // The cells of a view moved to the top come with the next captures, not the first one.
    assert!(
        pump_until(WAIT, || {
            term.imp().refresh_snapshot_blocking();
            !term.imp().snapshot().visible_search().is_empty()
        }),
        "the view's matches are highlighted"
    );
    {
        // Dropped before the main loop runs: a draw borrows the snapshot.
        let snap = term.imp().snapshot();
        let runs = snap.visible_search();
        // A match may wrap over two rows, or run past the view: a run spells part of it.
        for run in runs {
            let text = run_text(&snap, run.row, run.first, run.last).to_lowercase();
            assert!(
                "needle".contains(&text),
                "a highlight off its match: {text:?}"
            );
        }
    }
    wait_for("the search never settled", || {
        term.search_settled_for_test()
    });
    assert_eq!(
        counted(&term.search_counter_for_test()).map(|(n, _)| n),
        Some(1_000),
        "the count survived the reflow"
    );
}

/// The text under a highlighted run.
fn run_text(
    snap: &tililix_render::compat::Snapshot,
    row: usize,
    first: usize,
    last: usize,
) -> String {
    snap.screen().row(row)[first..=last]
        .iter()
        .map(|c| c.c)
        .collect()
}

/// A pane in a background tab tells its maintainer it is hidden, which then
/// spaces the pane's pokes out itself; revealing it tells the maintainer
/// again and pokes it once.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_hidden_pane_tells_its_maintainer"]
fn a_hidden_pane_tells_its_maintainer() {
    let (app, wid, tid) = seeded_search_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    term.grab_focus();
    wait_for("the pane never showed", || {
        term.search_told_visible_for_test() == Some(true)
    });
    let other = background_tab(&app, wid, tid);
    activate(&app, wid, other);
    wait_for("the maintainer was not told it is hidden", || {
        term.search_told_visible_for_test() == Some(false)
    });
    wait_for("the maintainer never settled", || {
        term.search_settled_for_test()
    });
    let turns = term.search_stats_for_test().turns;
    activate(&app, wid, tid);
    wait_for("the maintainer was not told it is shown", || {
        term.search_told_visible_for_test() == Some(true)
    });
    wait_for("a reveal never poked the maintainer", || {
        term.search_stats_for_test().turns > turns
    });
}

/// With the keys in the card the pane looks focused, its cursor is hollow,
/// and its output is drawn at once (never paced).
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh card_focus_keeps_pane_unfaded_with_hollow_cursor"]
fn card_focus_keeps_pane_unfaded_with_hollow_cursor() {
    let (app, _tid, term) = open_card();
    term.imp().queue_draw();
    await_frame(&term);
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
    let (app, _wid, tid) = seeded_search_app();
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
    let (app, _wid, tid) = seeded_search_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    let grid = || {
        term.imp().with_terminal(LockSite::Other, |t| {
            let size = t.engine().size();
            (usize::from(size.rows), usize::from(size.cols))
        })
    };
    let before = grid();
    term.open_find();
    assert!(pump_until(Duration::from_secs(2), || term.search_open_for_test()));
    term.find_card_for_test()
        .expect("card")
        .entry
        .set_text("abc");
    // A frame-count wait: the grid must not change in these frames.
    wait_frames(&term, 6);
    assert_eq!(grid(), before);
    term.close_find();
    wait_frames(&term, 6);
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
    wait_for("no scrollbar showed", || card.root.margin_end() > 0);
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
    wait_for("the counter was never allocated", || {
        card.counter.width() > 0
    });
    point_at_xy(
        &card.counter,
        f64::from(card.counter.width()) / 2.0,
        f64::from(card.counter.height()) / 2.0,
    );
    xdotool(&["mousedown", "1"]);
    let mut xs = Vec::new();
    for _ in 0..12 {
        xdotool(&["mousemove_relative", "--", "-25", "0"]);
        let prev = xs.last().copied();
        wait_for("the card never followed the pointer", || {
            card.child_position(overlay, card.root.upcast_ref())
                .is_some_and(|at| prev.is_none_or(|p| at.x() < p))
        });
        let at = card
            .child_position(overlay, card.root.upcast_ref())
            .expect("follows the pointer");
        xs.push(at.x());
    }
    let down = wrapper.height() * 3 / 4;
    let y0 = card
        .child_position(overlay, card.root.upcast_ref())
        .map(|at| at.y());
    xdotool(&["mousemove_relative", "--", "0", &down.to_string()]);
    wait_for("the card never followed the pointer down", || {
        card.child_position(overlay, card.root.upcast_ref())
            .is_some_and(|at| y0.is_none_or(|y| at.y() > y))
    });
    let low = card
        .child_position(overlay, card.root.upcast_ref())
        .expect("still dragging");
    assert!(
        low.y() + low.height() <= wrapper.height(),
        "kept inside the pane"
    );
    xdotool(&["mouseup", "1"]);
    wait_for("the card never snapped to a corner", || {
        (card.root.halign(), card.root.valign()) == (gtk4::Align::Start, gtk4::Align::End)
    });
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
    wait_for("the pane never got the keys", || term.has_focus());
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
    await_moved_pane(&app, moved, tid);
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
    let (app, _wid, tid) = seeded_search_app();
    let moved = focused_pane(&app, tid);
    let term = terminal(&app, tid, moved);
    let _other = split(&app, tid, moved);
    term.grab_focus();
    wait_for("the pane never got the keys", || term.has_focus());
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
    await_moved_pane(&app, moved, tid);
    let (_, new_tid) = app
        .workspace()
        .borrow()
        .locate_pane(moved)
        .expect("lives on");
    let term = terminal(&app, new_tid, moved);
    assert!(term.search_maintainer_running_for_test(), "the same worker");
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
    let (app, _wid, tid) = seeded_search_app();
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
        panes[1].search_maintainer_running_for_test(),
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
    let (app, _wid, tid) = seeded_search_app();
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
        drain_idle();
    }
    term.close_find();
    term.open_find();
    wait_for("the card never opened", || term.search_open_for_test());
    wait_for("the fill never ended", || {
        term.search_maintainer_running_for_test() && term.search_settled_for_test()
    });
    term.close_find();
    drain_idle();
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
    let (app, _wid, tid) = seeded_search_app();
    let first = focused_pane(&app, tid);
    let second = split(&app, tid, first);
    let tab = app.tab_widget(tid).expect("tab widget");
    tab.request_focus(first);
    wait_for("the pane never got the keys", || {
        terminal(&app, tid, first).has_focus()
    });
    let term = terminal(&app, tid, first);
    term.open_find();
    assert!(
        pump_until(Duration::from_secs(2), || term
            .find_card_for_test()
            .is_some_and(|c| c.root.is_visible() && entry_has_focus(&c))),
        "the card opens with the keys"
    );
    tab.close_pane(second);
    wait_for("the sibling never closed", || {
        app.workspace()
            .borrow()
            .tab(tid)
            .is_some_and(|t| t.layout.leaves().len() == 1)
    });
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
    drain_idle();
    term.activate_action("terminal.find", None)
        .expect("the tab's terminal.find");
    wait_for("the entry never got the keys", || entry_has_focus(&card));
    // A frame-count wait: the action must select nothing in these frames.
    wait_frames(&term, 3);
    assert!(entry_has_focus(&card), "the entry has the keys");
    assert_eq!(card.entry.selection_bounds(), None, "nothing selected");
}

/// Width of `term`'s scrollbar while it shows, else 0.
fn scrollbar_px(term: &TerminalWidget) -> f32 {
    term.imp()
        .scrollbar_widget
        .borrow()
        .as_ref()
        .and_then(glib::WeakRef::upgrade)
        .filter(|s| s.get_visible())
        .map_or(0.0, |s| s.width() as f32)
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
        let scrollbar = scrollbar_px(&term);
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
            let rests = || {
                let Some(b) = card.root.compute_bounds(&wrapper) else {
                    return false;
                };
                let x_ok = if fx < 0.5 {
                    b.x() == gap
                } else {
                    w - scrollbar - (b.x() + b.width()) == gap
                };
                let y_ok = if fy < 0.5 {
                    b.y() - top == gap
                } else {
                    h - (b.y() + b.height()) == gap
                };
                x_ok && y_ok
            };
            wait_for(
                &format!("{name}: the card never rested in its corner"),
                rests,
            );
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
    wait_for("no scrollbar showed", || scrollbar_px(&term) > 0.0);
    check(true);
}

/// In a pane narrower than the card's natural width the card shrinks to fit
/// inside its margins, its entry never under 8 characters; in a wide pane it
/// is as wide as its count text, so a shorter count gives a narrower card.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh the_card_fits_a_narrow_pane"]
fn the_card_fits_a_narrow_pane() {
    let (app, tid, term) = open_card();
    // No real search: its results would replace the counts set below.
    if let Some(maintainer) = term.imp().maintainer_for_dispose() {
        maintainer.stop();
    }
    let card = term.find_card_for_test().expect("card");
    let bare = card.root.width();
    card.entry.set_text("a");
    card.set_counter("999/9999", false, "", false);
    // The card relays out over the count.
    wait_for("the card never grew for its count", || {
        card.root.width() > bare
    });
    let wide = card.root.width();
    let gap = crate::find_card::CARD_GAP;
    let smallest = wide - card.entry_room() + card.entry_floor();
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
    let inside = || {
        let Some(b) = term
            .parent()
            .and_then(|wrapper| card.root.compute_bounds(&wrapper))
        else {
            return false;
        };
        let w = wrapper_width() as f32;
        b.x() >= gap as f32
            && b.x() + b.width() <= w - gap as f32
            && card.entry_room() >= card.entry_floor()
    };
    wait_for("the card never fit its narrow pane", inside);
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
        card.entry_room() >= card.entry_floor(),
        "at least 8 characters"
    );
    let tab = app.tab_widget(tid).expect("tab");
    for other in others {
        tab.close_pane(other);
        wait_for("the pane never closed", || {
            app.tab_widget(tid)
                .is_some_and(|t| t.terminal_for(other).is_none())
        });
    }
    window.set_default_size(1200, 600);
    assert!(
        pump_until(Duration::from_secs(3), || wrapper_width() > wide),
        "the pane is wide again"
    );
    wait_for("the card never regained its width", || {
        card.root.width() == wide
    });
    let mut widths = Vec::new();
    for label in ["1/10", "999/9999"] {
        card.set_counter(label, false, "", false);
        // No spinner shows, so its slot takes no room between them.
        let gap = crate::find_card::CARD_SPACING as f32;
        let ordered = || {
            let (Some(entry), Some(counter)) = (
                card.entry.compute_bounds(&card.root),
                card.counter.compute_bounds(&card.root),
            ) else {
                return false;
            };
            entry.x() == counter.x() + counter.width() + gap
        };
        // Frames first: a stale layout already satisfies the check below.
        wait_frames(&term, 4);
        wait_for("the entry never followed the counter", ordered);
        widths.push(card.root.width());
    }
    assert!(
        widths[0] < widths[1],
        "the card follows its count: {widths:?}"
    );
    assert_eq!(widths[1], wide, "the full width again");
}

/// The highlighted runs of a fresh copy of the pane's frame: each run's row
/// text and its columns.
fn highlighted(term: &TerminalWidget) -> Vec<(String, usize, usize)> {
    term.imp().refresh_snapshot_blocking();
    let snap = term.imp().snapshot();
    // The current match is drawn twice (plain, then over it): once here.
    let mut runs: Vec<_> = snap
        .visible_search()
        .iter()
        .map(|run| {
            (
                run.row,
                run.first,
                run.last,
                run_text(&snap, run.row, run.first, run.last),
            )
        })
        .collect();
    runs.sort();
    runs.dedup();
    runs.into_iter()
        .map(|(_, first, last, text)| (text, first, last))
        .collect()
}

/// Types `query`, then waits until the answer is complete, the copy settled
/// and the frame shows highlights built from that very state.
fn search_and_settle(term: &TerminalWidget, query: &str) {
    search_for(term, query);
    wait_for("the copy never settled", || term.search_settled_for_test());
}

/// Matches in view are drawn on the cells that spell them, none elsewhere.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh visible_matches_highlight_the_right_cells"]
fn visible_matches_highlight_the_right_cells() {
    let (_app, _tid, term) = open_card();
    print_lines(&term, &numbered(40, 4));
    search_and_settle(&term, "needle");
    let runs = highlighted(&term);
    assert!(!runs.is_empty(), "matches in view are highlighted");
    for (text, first, last) in &runs {
        assert_eq!(text.to_lowercase(), "needle");
        assert_eq!((*first, *last), (*first, *first + 5), "six cells wide");
    }
    // The view shows the last 24 lines: every fourth holds a match.
    assert_eq!(runs.len(), 5, "one run per visible match");
    let selected = term
        .imp()
        .snapshot()
        .search()
        .map(|c| c.selected.clone())
        .unwrap_or_default();
    assert!(!selected.is_empty(), "typing selected the newest match");
}

/// Past the per-frame cap, matches get whole-row highlights instead of exact cells.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh highlight_cap_falls_back_to_whole_rows"]
fn highlight_cap_falls_back_to_whole_rows() {
    let (_app, _tid, term) = open_card();
    let filler = "a".repeat(78);
    let lines: Vec<String> = (0..30).map(|_| filler.clone()).collect();
    print_lines(&term, &lines);
    search_and_settle(&term, "a");
    let runs = highlighted(&term);
    let cols = term
        .imp()
        .with_terminal(LockSite::Other, |t| usize::from(t.engine().size().cols))
        .expect("the terminal");
    let exact = runs.iter().filter(|(_, first, last)| first == last).count();
    let whole = runs
        .iter()
        .filter(|(_, first, last)| (*first, *last) == (0, cols - 1))
        .count();
    // The cap bounds the plain highlights; the current match is always drawn exactly, on top.
    assert!(exact <= 256 + 1, "{exact} exact matches in a frame");
    assert!(whole > 0, "the rest fell back to whole rows: {runs:?}");
}

/// Wide characters and tabs before a match do not shift its highlight.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh wide_and_tab_lines_highlight_correctly"]
fn wide_and_tab_lines_highlight_correctly() {
    let (_app, _tid, term) = open_card();
    print_lines(
        &term,
        &[
            "中文 needle after wide".to_string(),
            "a\tb\tneedle after tabs".to_string(),
            "é à ü needle after accents".to_string(),
        ],
    );
    search_and_settle(&term, "needle");
    let runs = highlighted(&term);
    assert_eq!(runs.len(), 3, "{runs:?}");
    for (text, _, _) in &runs {
        assert_eq!(text.to_lowercase(), "needle", "{runs:?}");
    }
    assert_eq!(runs[0].1, 5, "after two wide characters and a blank");
}

/// Next goes to an older match in the history and scrolls it into view.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh next_match_scrolls_to_a_history_match"]
fn next_match_scrolls_to_a_history_match() {
    let (_app, _tid, term) = open_card();
    print_lines(&term, &numbered(300, 30));
    search_and_settle(&term, "needle");
    let offset = || term.imp().viewport_for_test().1;
    let before = offset();
    for _ in 0..3 {
        assert!(term.find_nav(Nav::Next));
        drain_idle();
    }
    assert!(offset() < before, "the view followed the match up");
    term.imp().refresh_snapshot_blocking();
    let snap = term.imp().snapshot();
    let selected = snap
        .search()
        .map(|c| c.selected.clone())
        .unwrap_or_default();
    assert!(!selected.is_empty(), "the current match is in view");
    let rows: String = selected
        .iter()
        .map(|run| run_text(&snap, run.row, run.first, run.last))
        .collect();
    assert!(rows.contains("needle"), "{rows:?}");
    let counter = term.search_counter_for_test();
    assert!(counter.starts_with("4/"), "{counter}");
}

/// A match far into one very long line takes several lock turns to place;
/// the view gets there, and the card never blocks meanwhile.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_match_deep_in_a_huge_line_places_over_several_turns"]
fn a_match_deep_in_a_huge_line_places_over_several_turns() {
    let (_app, _tid, term) = open_card();
    // Non-ASCII filler: placing past it costs a scan, ASCII is skipped eight bytes at a time.
    let mut line = "é".repeat(80 * 6_000);
    line.push_str("needle");
    feed_lines(&term, &[line]);
    let mut rest: Vec<String> = (0..300).map(|i| format!("filler {i}")).collect();
    rest.push("the newest needle".into());
    feed_lines(&term, &rest);
    search_for(&term, "needle");
    // The newest match is on the last line; the next older one is the deep one,
    // on the row its byte falls on.
    let cols = term
        .imp()
        .with_terminal(LockSite::Other, |t| usize::from(t.engine().size().cols))
        .expect("the terminal");
    // Row counts of the open tail are estimates, so the view is judged by its anchor: the line
    // it hangs from is the deep line, past the rows its cells need.
    let on_deep_match = || {
        term.imp().refresh_snapshot_blocking();
        let top = term.imp().snapshot().frame().viewport().top;
        top.is_some_and(|p| p.off as usize >= cols * 5_000)
    };
    assert!(!on_deep_match());
    assert!(term.find_nav(Nav::Next));
    assert!(
        !on_deep_match(),
        "the first lock turn formats a bounded number of rows, not the whole line"
    );
    wait_for("the view never reached the deep match", on_deep_match);
    // Too deep for a frame's own locate: the cells navigation found are drawn.
    wait_for("the deep match is not highlighted", || {
        term.imp().refresh_snapshot_blocking();
        term.imp()
            .snapshot()
            .search()
            .is_some_and(|c| !c.selected.is_empty())
    });
}

/// A match that starts on the view's last row and wraps onto the next one is
/// scrolled in whole.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_match_wrapping_below_the_view_is_scrolled_whole"]
fn a_match_wrapping_below_the_view_is_scrolled_whole() {
    let (_app, _tid, term) = open_card();
    let cols = term
        .imp()
        .with_terminal(LockSite::Other, |t| usize::from(t.engine().size().cols))
        .expect("the terminal");
    let mut lines: Vec<String> = (0..100).map(|i| format!("before {i}")).collect();
    // "needle" starts three columns before the row's end.
    lines.push(format!("{}needle", "x".repeat(cols - 3)));
    lines.extend((0..100).map(|i| format!("after {i}")));
    feed_lines(&term, &lines);
    search_for(&term, "needle");
    let key = term
        .imp()
        .search
        .selected(ScreenKey::Primary)
        .expect("typing selected the only match");
    let start_row = row_of_line(&term, key.line);
    let end_row = start_row + 1;
    // The view ends on the match's first row: its last three letters are below.
    let scroll_to = |row: u64| {
        term.imp().scroll_to_row_for_test(row);
        term.imp().sync_adjustment_from_terminal();
    };
    let view = || term.imp().viewport_for_test();
    let (_, _, len) = view();
    scroll_to(start_row + 1 - len);
    let (_, offset, _) = view();
    assert_eq!(
        offset + len - 1,
        start_row,
        "the match starts on the last row"
    );
    assert!(term.find_nav(Nav::Next));
    let (_, offset, len) = view();
    assert!(
        offset <= start_row && end_row < offset + len,
        "the whole match is in view: rows {start_row}..={end_row} in {offset}+{len}"
    );
}

/// A match whose rows were pruned is dropped when the user navigates to it.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_match_on_pruned_bytes_is_dropped_when_resolved"]
fn a_match_on_pruned_bytes_is_dropped_when_resolved() {
    let (app, _wid, tid) = seeded_search_app();
    // A pane with a short scrollback, running `cat`.
    let mut config = app.config();
    let profile = config.default_profile.clone();
    let settings = config.profiles.entry(profile).or_default();
    settings.shell = "cat".into();
    settings.scrollback_lines = 200;
    app.set_config_for_test(config);
    let pane = split(&app, tid, focused_pane(&app, tid));
    let term = terminal(&app, tid, pane);
    term.grab_focus();
    term.open_find();
    wait_for("the card never opened", || term.search_open_for_test());
    feed_lines(&term, &numbered(20, 5));
    let old = first_line(&term);
    let flood: Vec<String> = (0..3_000).map(|i| format!("filler {i}")).collect();
    feed_lines(&term, &flood);
    let first = first_line(&term);
    assert!(first > old, "the first line was pruned");
    term.inject_search_event_for_test(Event::Matches(MatchesUpdate {
        generation: term.search_generation_for_test(),
        matches: Arc::new(MatchSet::from_keys(
            &[tililix_core::search::matcher::Key { line: old, byte: 0 }],
            &[],
            false,
        )),
        content: 0,
        screen: ScreenKey::Primary,
    }));
    // A needle is needed for the card to navigate: the copy is not asked.
    term.imp().search.query.replace("needle".into());
    assert!(term.find_nav(Nav::Next));
    drain_idle();
    assert_eq!(
        term.search_counter_for_test(),
        "0/1",
        "dropped: nothing selected, the count stays"
    );
}

/// The oldest kept line of the pane's history, as the search names lines.
fn first_line(term: &TerminalWidget) -> u64 {
    let shared = term.imp().shared_for_test().expect("the terminal");
    shared
        .history_snapshot()
        .expect("a snapshot")
        .first_line()
        .get()
}

/// The first row of sealed line `line`, counted from the oldest kept line.
fn row_of_line(term: &TerminalWidget, line: u64) -> u64 {
    let width = term.imp().snapshot().frame().viewport().width;
    let id = tililix_engine::storage::LineId::ORIGIN
        .saturating_add(line.saturating_sub(tililix_engine::storage::LineId::ORIGIN.get()));
    let mut cache =
        tililix_engine::storage::BlockCache::new(tililix_engine::storage::MIN_CACHE_BYTES);
    let sealed_end = term
        .imp()
        .shared_for_test()
        .and_then(|sh| sh.history_snapshot())
        .expect("a snapshot")
        .sealed_end();
    // The line may be unsealed: read it from a copy of the tail, whose rows are absolute.
    term.imp()
        .with_terminal(LockSite::Other, |t| {
            let set = t.engine().screens();
            let screen = set.get(ScreenKey::Primary);
            let lines = screen
                .lines_from(set.tables(), sealed_end, usize::MAX)
                .expect("a copy");
            lines
                .rows_of_lines(width, id..id.saturating_add(1), &mut cache)
                .expect("rows")
                .first_row
        })
        .expect("the terminal")
}

/// A card with no maintainer behind it: the tests say what the search is
/// doing. Opened, its query typed, its generation 0.
fn quiet_card() -> (Application, TerminalWidget) {
    let (app, _tid, term) = open_card();
    if let Some(maintainer) = term.imp().maintainer_for_dispose() {
        maintainer.stop();
    }
    term.imp().search.open.set(true);
    term.imp().set_query("needle");
    (app, term)
}

fn progress(state: Progress) -> Event {
    Event::Progress(ProgressUpdate {
        generation: 0,
        state,
    })
}

fn matches_of(keys: &[tililix_core::search::matcher::Key]) -> Event {
    Event::Matches(MatchesUpdate {
        generation: 0,
        matches: Arc::new(MatchSet::from_keys(&[], keys, false)),
        content: 0,
        screen: ScreenKey::Primary,
    })
}

const BUILDING: Progress = Progress::Building {
    scanned: 1,
    backlog: 10,
};

/// While building with nothing found, only the spinner shows: no counter.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh counter_blank_and_spinner_shown_while_building_with_no_match"]
fn counter_blank_and_spinner_shown_while_building_with_no_match() {
    let (_app, term) = quiet_card();
    let card = term.find_card_for_test().expect("a card");
    term.inject_search_event_for_test(progress(BUILDING));
    term.age_search_building_for_test(Duration::from_millis(250));
    assert!(card.spinner_shown(), "the spinner shows");
    assert_eq!(
        card.spinner.tooltip_text().as_deref(),
        Some("Searching, 10 % of the history")
    );
    assert!(card.counter.text().is_empty(), "no 0/0 while searching");
    assert!(!card.entry.has_css_class("error"));
    // Matches found while still building: the counter shows, the spinner stays.
    term.inject_search_event_for_test(matches_of(&[tililix_core::search::matcher::Key {
        line: 5,
        byte: 0,
    }]));
    assert!(!card.counter.text().is_empty() && card.counter.get_visible());
    assert!(!card.counter.text().ends_with('+'), "building adds no plus");
    // A new epoch starts the wait again, and its timer shows the spinner by itself.
    term.imp().search.building_since.set(None);
    term.inject_search_event_for_test(progress(BUILDING));
    assert!(!card.spinner_shown(), "the wait started again");
    assert!(
        pump_until(Duration::from_secs(2), || card.spinner_shown()),
        "the delay timer never showed the spinner"
    );
}

/// Opening the card on a pane whose copy holds a very long line answers the
/// first query from the copy: the terminal is not read again.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh card_opened_on_a_5m_line_copy_answers_from_the_copy"]
fn card_opened_on_a_5m_line_copy_answers_from_the_copy() {
    let (app, _wid, tid) = seeded_search_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    let mut line = "x".repeat(1_000_000);
    line.push_str(" needle");
    feed_lines(&term, &[line]);
    // Lines past the active area, so the long one is history: the copy has it.
    feed_lines(&term, &numbered(60, 1000));
    wait_for("the copy never caught up", || {
        term.search_settled_for_test()
    });
    let read = term.search_stats_for_test().lines_read;
    term.grab_focus();
    term.open_find();
    wait_for("the card never opened", || term.search_open_for_test());
    term.find_card_for_test()
        .expect("a card")
        .entry
        .set_text("needle");
    wait_for("no answer from the kept copy", || {
        term.search_counter_for_test().ends_with("/2")
    });
    assert_eq!(
        term.search_stats_for_test().lines_read,
        read,
        "answered from the copy, not from the terminal"
    );
}

/// Typing a needle logs nothing that carries it, at any level.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh the_find_card_logs_no_needle"]
fn the_find_card_logs_no_needle() {
    use super::engine_selection_tests::CAPTURE;
    assert!(
        log::set_logger(&CAPTURE).is_ok(),
        "the test owns the logger"
    );
    log::set_max_level(log::LevelFilter::Trace);
    let (_app, _tid, term) = open_card();
    print_lines(&term, &[String::from("line with hunter2-needle")]);
    search_and_settle(&term, "hunter2-needle");
    let logs = CAPTURE.0.lock().expect("capture");
    assert!(
        logs.iter().all(|l| !l.contains("hunter2")),
        "a log line carries the needle: {logs:?}"
    );
}
