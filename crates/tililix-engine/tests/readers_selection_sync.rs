//! `sync` and `release`: following the text, clamping, voiding, and giving every slot back.

mod selection_support;
use selection_support::*;
use tililix_engine::readers::selection::{
    Granularity::{Char, Word},
    Synced,
};
use tililix_engine::storage::{Pos, ScreenKey};

/// Catches: a selection kept but hidden, or one released without untracking.
#[test]
fn sync_on_another_screen_releases_and_clears() {
    let mut p = Pane::new(4, 20);
    p.feed("hello world");
    p.press(p.hit(0, 1), Word).expect("a press");
    assert_eq!(p.anchors(), 4);
    p.feed("\x1b[?1049h");
    let set = p.rig.screens_mut();
    let sel = p.sel.as_mut().expect("a selection");
    assert_eq!(sel.sync(set, ScreenKey::Alternate), Synced::Cleared);
    assert_eq!(sel.sync(set, ScreenKey::Alternate), Synced::Cleared);
    assert_eq!(p.anchors(), 0);
    assert_eq!(p.span(), None);
    assert_eq!(p.text(), None);
    assert!(!p.sel.as_ref().expect("a selection").has_origin());
}

#[test]
fn a_selection_follows_its_text_through_scrolling_output() {
    let mut p = Pane::new(4, 20);
    p.feed("one\r\ntwo\r\nthree");
    p.press(p.hit(1, 1), Word).expect("a press");
    assert_eq!(p.text(), Some("two".into()));
    let span = p.span();
    p.lines(10, "y");
    // Stored lines keep their ids, so a scroll alone moves no position.
    assert_eq!(p.sync(), Synced::Unchanged);
    assert_eq!(p.text(), Some("two".into()));
    assert_eq!(p.span(), span);
    p.release();
}

#[test]
fn sync_twice_is_unchanged() {
    let mut p = Pane::history();
    p.press(p.stored_hit(0, 0), Word).expect("a press");
    p.lines(3, "y");
    let _ = p.sync();
    assert_eq!(p.sync(), Synced::Unchanged);
    p.release();
}

/// Catches: a dropped anchor left registered (a slot leak).
#[test]
fn dropped_anchors_are_untracked_by_sync() {
    let mut p = Pane::history();
    let baseline = p.anchors();
    p.press(p.stored_hit(0, 0), Char).expect("a press");
    p.extend(p.stored_hit(1, 0), Char).expect("a step");
    assert_eq!(p.anchors(), baseline + 4);
    p.feed("\x1b[3J");
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.anchors(), baseline);
}

#[test]
fn sync_after_the_events_were_drained_still_sees_the_drop() {
    let mut p = Pane::history();
    p.press(p.stored_hit(0, 0), Char).expect("a press");
    p.extend(p.stored_hit(1, 0), Char).expect("a step");
    p.feed("\x1b[3J");
    let (mut notices, mut events) = (Vec::new(), Vec::new());
    p.rig
        .screens_mut()
        .get_mut(ScreenKey::Primary)
        .take_history_events(&mut notices, &mut events);
    let sel = p.sel.as_ref().expect("a selection");
    assert!(events.iter().any(|e| sel.owns(e.anchor)), "{events:?}");
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.anchors(), 0);
}

/// Catches: feeding `reconcile` fresh positions for the survivor and a stale `was` for the
/// dropped end.
#[test]
fn sync_orders_ends_by_the_last_sync_not_by_mixed_positions() {
    let mut p = Pane::new(5, 20);
    p.rig.set_history(false);
    p.feed("1\r\n2\r\n3\r\n4\r\n5");
    p.press(p.hit(1, 0), Char).expect("a press");
    p.extend(p.hit(2, 0), Char).expect("a step");
    p.feed("\r\n\r\n");
    assert_eq!(p.sync(), Synced::Clamped);
    assert_eq!(p.span(), Some((p.cell(0, 0), p.cell(0, 0))));
    p.release();
}

/// Catches: an origin that is kept after its text went.
#[test]
fn a_voided_origin_leaves_the_shown_selection() {
    let mut p = Pane::history();
    p.budget_lines(6);
    p.press(p.stored_hit(0, 0), Word).expect("a press");
    p.extend(p.hit(4, 0), Word).expect("a step");
    p.lines(5, "x");
    p.settle();
    assert_eq!(p.sync(), Synced::Clamped);
    let sel = p.sel.as_ref().expect("a selection");
    assert!(!sel.has_origin());
    assert_eq!(
        p.span().expect("a span").0,
        Pos {
            line: p.first_line(),
            off: 0
        }
    );
    assert_eq!(p.anchors(), 2);
    p.release();
}

#[test]
fn a_dead_selection_stays_dead() {
    let mut p = Pane::history();
    let baseline = p.anchors();
    p.press(p.stored_hit(0, 0), Word).expect("a press");
    p.feed("\x1b[3J");
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.span(), None);
    assert_eq!(p.sel.as_ref().expect("a selection").anchors().count(), 0);
    p.release();
    assert_eq!(p.anchors(), baseline);
}

#[test]
fn moved_and_unchanged_are_reported_for_the_highlight_only() {
    // History off: rows that leave renumber the lines, so a surviving end's position changes.
    let mut p = Pane::new(5, 20);
    p.rig.set_history(false);
    p.feed("1\r\n2\r\n3\r\n4\r\n5");
    p.press(p.hit(3, 0), Char).expect("a press");
    p.extend(p.hit(4, 0), Char).expect("a step");
    p.feed("\r\n");
    assert_eq!(p.sync(), Synced::Moved);
    assert_eq!(p.sync(), Synced::Unchanged);
    p.release();

    // A prune that voids only the origin leaves the highlight where it was.
    let mut p = Pane::history();
    p.budget_lines(6);
    p.press(p.stored_hit(0, 0), Char).expect("a press");
    p.extend(p.hit(4, 0), Char).expect("a step");
    p.lines(5, "x");
    p.settle();
    let _ = p.sync();
    assert_eq!(p.sync(), Synced::Unchanged);
    p.release();
}

#[test]
fn a_clamped_end_stays_inside_the_kept_history() {
    let mut p = Pane::history();
    p.budget_lines(6);
    p.press(p.stored_hit(0, 0), Word).expect("a press");
    p.extend(p.hit(4, 0), Word).expect("a step");
    p.lines(5, "x");
    p.settle();
    assert_eq!(p.sync(), Synced::Clamped);
    assert!(p.span().expect("a span").0.line >= p.first_line());
    let screen = p.screen();
    for a in p.sel.as_ref().expect("a selection").anchors() {
        assert!(
            matches!(
                screen.anchor_pos(a),
                tililix_engine::storage::AnchorState::At(_)
            ),
            "{:?}",
            screen.anchor_pos(a)
        );
    }
    p.release();
}
