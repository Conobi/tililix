//! Anchors across resize: reflow, thaw, pull, cut, and a refusal.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{
    AnchorPolicy, AnchorState, CursorTrack, DropReason, Pos, PromptRedraw, ResizeError, ResizeOpts,
    Size,
};

/// Twelve lines of 3 to 44 characters: they wrap at most widths and several leave the grid.
fn fill(rig: &mut Rig) {
    for i in 0..12 {
        let n = 3 + (i * 7) % 41;
        let body: String = "abcdefghij".repeat(5).chars().take(n).collect();
        rig.line(&format!("{i:02}{body}"));
    }
}

/// Catches: mapping an anchor by its old row and column instead of by its logical offset, which
/// moves it onto other text as soon as a line wraps differently.
#[test]
fn positions_survive_resize() {
    for pull in [false, true] {
        let mut rig = Rig::new(8, 30).small_blocks(8);
        fill(&mut rig);
        let mut anchors = Vec::new();
        for row in 0..8u16 {
            let p = at(&rig.s, row, 1);
            anchors.push((rig.s.track(p, AnchorPolicy::DropOnChange).unwrap(), p));
        }
        for (rows, cols) in [(8, 13), (5, 7), (9, 40), (4, 5), (8, 30), (6, 9), (8, 80)] {
            rig.resize(rows, cols, true, pull);
            for (a, p) in &anchors {
                match rig.s.anchor_pos(*a) {
                    AnchorState::At(q) => assert_eq!(q, *p, "{rows}x{cols} pull={pull}"),
                    AnchorState::Dropped(DropReason::Discarded) => {} // fell below a short grid
                    other => panic!("{other:?} at {rows}x{cols} pull={pull}"),
                }
            }
        }
    }
}

#[test]
fn an_anchor_in_the_thawed_open_prefix_keeps_its_offset() {
    let mut rig = Rig::new(4, 10).small_blocks(8);
    rig.line(&"k".repeat(35));
    rig.lines(3, "n");
    rig.s.settle(&rig.t);
    let first = rig.s.frozen().first_line();
    assert!(
        rig.s.frozen().frozen_end() > first,
        "the long line is stored"
    );
    let p = Pos {
        line: first,
        off: 12,
    };
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    rig.resize(4, 25, true, true);
    assert_eq!(rig.s.anchor_pos(a), AnchorState::At(p));
}

#[test]
fn a_cut_without_reflow_keeps_the_row_and_clamps_the_column() {
    let mut rig = Rig::new(4, 20);
    rig.line("abcdefghijklmnopqrst");
    let p = at(&rig.s, 0, 18);
    let a = rig.s.track(p, AnchorPolicy::ClampOnChange).unwrap();
    rig.resize(4, 10, false, false);
    let (AnchorState::At(q) | AnchorState::Clamped(q)) = rig.s.anchor_pos(a) else {
        panic!("kept")
    };
    assert_eq!((q.line, q.off), (p.line, 9));
}

/// Catches: anchors re-placed before a resize that is then refused.
#[test]
fn a_refused_resize_changes_no_anchor() {
    let mut rig = Rig::new(4, 20);
    let p = at(&rig.s, 1, 3);
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    let mut tr = [CursorTrack {
        row: 1,
        col: 1,
        pending_wrap: false,
    }];
    let opts = ResizeOpts {
        reflow: true,
        pull_history: false,
        prompt: PromptRedraw::None,
    };
    for size in [
        Size {
            rows: u16::MAX,
            cols: u16::MAX,
        },
        Size {
            rows: 1000,
            cols: u16::MAX,
        },
    ] {
        let e = rig.s.resize(&mut rig.t, size, opts, &mut tr);
        assert_eq!(e.unwrap_err(), ResizeError::TooLarge);
    }
    assert_eq!(rig.s.anchor_pos(a), AnchorState::At(p));
}

#[test]
fn rows_pushed_below_a_shorter_window_drop_or_clamp_their_anchors() {
    let mut rig = Rig::new(8, 20);
    rig.lines(2, "a");
    let low = at(&rig.s, 7, 0);
    let (d, c) = (
        rig.s.track(low, AnchorPolicy::DropOnChange).unwrap(),
        rig.s.track(low, AnchorPolicy::ClampOnChange).unwrap(),
    );
    rig.resize(2, 20, false, false);
    assert_eq!(
        rig.s.anchor_pos(d),
        AnchorState::Dropped(DropReason::Discarded)
    );
    assert!(matches!(rig.s.anchor_pos(c), AnchorState::Clamped(_)));
}

/// Catches: an anchor on a head row (reflowed above the window) that is not converted when the
/// row freezes, leaving it on a recycled row.
#[test]
fn a_row_that_resize_freezes_keeps_its_anchors_as_stored_positions() {
    let mut rig = Rig::new(6, 40).small_blocks(8);
    for _ in 0..6 {
        rig.line(&"h".repeat(12));
    }
    let p = at(&rig.s, 0, 2);
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    rig.resize(6, 5, true, false); // each line wraps to three rows: the top rows go to history
    assert_eq!(rig.s.anchor_pos(a), AnchorState::At(p));
    assert!(
        rig.s.frozen().frozen_end() > p.line,
        "the anchor's line is stored now"
    );
}

/// Catches: a pulled line's anchors left as stored positions after the line became live rows.
#[test]
fn an_anchor_on_a_line_the_resize_pulls_back_follows_it_into_the_grid() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.lines(12, "p");
    rig.s.settle(&rig.t);
    let end = rig.s.frozen().frozen_end();
    let p = Pos {
        line: id_at(end.get() - 1),
        off: 1,
    };
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    rig.resize(8, 20, true, true); // taller: the newest stored lines return to the grid
    assert_eq!(rig.s.anchor_pos(a), AnchorState::At(p));
    assert!(find_cell(&rig.s, p).is_some(), "it is on a live cell now");
}
