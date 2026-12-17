//! A selection's visible span on a frame, and hit events from scrolled and stale frames.

mod selection_support;
use selection_support::*;
use tililix_engine::readers::frame::{
    Colours, CursorView, Frame, FrameInputs, FrameModes, RowKind, SideState, ViewRequest,
};
use tililix_engine::readers::selection::{Granularity::Char, SelectionError};
use tililix_engine::storage::{Anchor, AnchorPolicy};

fn capture(p: &mut Pane, frame: &mut Frame, req: ViewRequest) {
    let colours = Colours::default();
    let side = SideState {
        cursor: CursorView::default(),
        colours: &colours,
        modes: FrameModes::default(),
        cell_px: (8, 16),
    };
    let (screen, tables) = p.rig.screens_mut().split_active();
    frame
        .begin(FrameInputs::new(screen, tables, side), req)
        .expect("begin")
        .complete();
}

/// A 4 x 20 pane with 40 settled lines `row N`, and the number of stored lines.
fn pane() -> (Pane, u64) {
    let mut p = Pane::new(4, 20).small_blocks();
    p.lines(40, "row ");
    p.settle();
    let n = p.screen().history_state().lines;
    (p, n)
}

fn anchor_on(p: &mut Pane, k: u64) -> Anchor {
    let at = p.stored(k, 0);
    let key = p.active();
    p.rig
        .screens_mut()
        .get_mut(key)
        .track_host(at, AnchorPolicy::DropOnChange)
        .expect("a host anchor")
}

fn select(p: &mut Pane, frame: &Frame, from: (usize, usize), to: (usize, usize)) {
    let a = frame.hit_at(from.0, from.1).expect("a hit");
    let b = frame.hit_at(to.0, to.1).expect("a hit");
    p.press(a, Char).expect("press");
    p.extend(b, Char).expect("extend");
}

/// Catches: `visible_span` reading the selection's ends from the wrong frame row once the
/// frame is half history, half live grid.
#[test]
fn a_selection_across_the_history_and_the_grid_gives_its_visible_cells() {
    let (mut p, n) = pane();
    let top = anchor_on(&mut p, n - 2);
    let mut frame = Frame::new();
    capture(&mut p, &mut frame, ViewRequest::at(top, 6));
    let kinds: Vec<_> = (0..6).map(|r| frame.row(r).kind()).collect();
    assert_eq!(&kinds[..2], [RowKind::Frozen, RowKind::Frozen], "{kinds:?}");
    assert!(kinds[2..].iter().all(|k| *k == RowKind::Live), "{kinds:?}");
    select(&mut p, &frame, (1, 1), (3, 2));
    let sel = p.sel.as_ref().expect("a selection");
    assert_eq!(frame.visible_span(sel), Some(((1, 1), (3, 2))));
    p.release();
}

/// Catches: a span that starts above the window not being clamped to the first row.
#[test]
fn a_selection_that_starts_above_the_window_is_clamped_to_its_first_row() {
    let (mut p, n) = pane();
    let wide = anchor_on(&mut p, n - 4);
    let mut frame = Frame::new();
    capture(&mut p, &mut frame, ViewRequest::at(wide, 8));
    select(&mut p, &frame, (0, 2), (4, 1));
    let narrow = anchor_on(&mut p, n - 2);
    capture(&mut p, &mut frame, ViewRequest::at(narrow, 6));
    let sel = p.sel.as_ref().expect("a selection");
    // the start (line n-4) is two lines above the window; the end is on row 2 of it
    assert_eq!(frame.visible_span(sel), Some(((0, 0), (2, 1))));
    p.release();
}

#[test]
fn a_selection_entirely_outside_the_window_has_no_visible_span() {
    let (mut p, n) = pane();
    let top = anchor_on(&mut p, n - 8);
    let mut frame = Frame::new();
    capture(&mut p, &mut frame, ViewRequest::at(top, 6));
    select(&mut p, &frame, (0, 0), (2, 3));
    let later = anchor_on(&mut p, n - 2);
    capture(&mut p, &mut frame, ViewRequest::at(later, 6));
    let sel = p.sel.as_ref().expect("a selection");
    assert_eq!(frame.visible_span(sel), None, "entirely above");
    capture(&mut p, &mut frame, ViewRequest::at(top, 6));
    let sel = p.sel.as_ref().expect("a selection");
    assert!(frame.visible_span(sel).is_some(), "back in view");
    p.release();
}

#[test]
fn a_press_without_a_drag_has_no_visible_span() {
    let (mut p, _) = pane();
    let mut frame = Frame::new();
    capture(&mut p, &mut frame, ViewRequest::follow(4));
    let hit = frame.hit_at(1, 1).expect("a hit");
    p.press(hit, Char).expect("press");
    let sel = p.sel.as_ref().expect("a selection");
    assert_eq!(frame.visible_span(sel), None);
    p.release();
}

/// Catches: `hit_at` tagging a half-history frame with one kind of row identity.
#[test]
fn hit_at_on_a_half_history_frame_has_no_identity_above_and_one_below() {
    let (mut p, n) = pane();
    let top = anchor_on(&mut p, n - 2);
    let mut frame = Frame::new();
    capture(&mut p, &mut frame, ViewRequest::at(top, 6));
    let frozen = frame.hit_at(1, 3).expect("frozen hit");
    let live = frame.hit_at(2, 3).expect("live hit");
    assert_eq!(frozen.uid, None);
    assert!(live.uid.is_some());
    assert_eq!(frozen.frame_live_epoch, live.frame_live_epoch);
    assert_eq!(frozen.pos, frame.pos_at(1, 3).unwrap());
    assert_eq!(live.pos, frame.pos_at(2, 3).unwrap());
}

/// Catches: a hit taken from a frame that predates ED 3 selecting erased text.
#[test]
fn a_hit_from_a_frame_older_than_a_clear_selects_nothing() {
    let (mut p, n) = pane();
    let top = anchor_on(&mut p, n - 8);
    let mut frame = Frame::new();
    capture(&mut p, &mut frame, ViewRequest::at(top, 6));
    let hit = frame.hit_at(1, 1).expect("a hit");
    p.feed("\x1b[3J");
    p.settle();
    assert!(matches!(p.press(hit, Char), Err(SelectionError::Gone)));
    assert!(p.sel.is_none());
    // the frame itself keeps what it drew until the next capture; that capture shows none of it
    capture(&mut p, &mut frame, ViewRequest::follow(4));
    for r in 0..4 {
        if let Some(h) = frame.hit_at(r, 0) {
            assert!(h.uid.is_some(), "only live rows remain");
        }
    }
}

/// Catches: a frame left blank by a failed read giving positions for the blank rows.
#[test]
fn a_frame_that_failed_to_fill_gives_no_hits_on_its_blank_rows() {
    let (mut p, n) = pane();
    let top = anchor_on(&mut p, n - 8);
    let mut frame = Frame::new();
    let colours = Colours::default();
    let side = SideState {
        cursor: CursorView::default(),
        colours: &colours,
        modes: FrameModes::default(),
        cell_px: (8, 16),
    };
    let (screen, tables) = p.rig.screens_mut().split_active();
    let pending = frame
        .begin(
            FrameInputs::new(screen, tables, side),
            ViewRequest::at(top, 6),
        )
        .expect("begin");
    // erase the scrollback between the lock hold and the fill
    p.feed("\x1b[3J");
    let report = pending.complete();
    assert!(report.needs_retry);
    for r in 0..6 {
        match frame.row(r).kind() {
            RowKind::Blank | RowKind::Corrupt => {
                assert!(frame.pos_at(r, 0).is_none() && frame.hit_at(r, 0).is_none());
            }
            _ => {}
        }
    }
    assert!((0..6).any(|r| frame.row(r).kind() == RowKind::Blank));
}
