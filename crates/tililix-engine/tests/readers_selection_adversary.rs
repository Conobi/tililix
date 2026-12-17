//! Hostile programs and hostile hits: nothing panics, nothing leaks, every refusal is exact.

mod selection_support;
use selection_support::*;
use tililix_engine::readers::selection::{
    Bounds,
    Granularity::{self, Char, Line, Word},
    Hit, Selection, SelectionError, Synced,
};
use tililix_engine::storage::{
    AnchorPolicy, LineId, Pos, RowFlags, ScreenKey, HOST_ANCHORS, MAX_ANCHORS,
};

/// Takes `n` host slots on the primary screen.
fn occupy(p: &mut Pane, n: usize) {
    let at = p.cell(0, 0);
    let screen = p.rig.screens_mut().get_mut(ScreenKey::Primary);
    for _ in 0..n {
        screen
            .track_host(at, AnchorPolicy::DropOnChange)
            .expect("a free host slot");
    }
}

/// Fills the placement quota the way a Kitty flood would; returns how many were tracked.
fn fill_placements(p: &mut Pane) -> usize {
    let at = p.cell(0, 0);
    let screen = p.rig.screens_mut().get_mut(ScreenKey::Primary);
    let mut n = 0;
    while screen.track(at, AnchorPolicy::DropOnChange).is_ok() {
        n += 1;
    }
    n
}

#[test]
fn selection_anchor_flood_keeps_the_old_selection() {
    let mut p = Pane::new(4, 20);
    p.feed("hello world");
    p.press(p.hit(0, 1), Word).expect("a press");
    occupy(&mut p, HOST_ANCHORS - 4);
    let (span, text) = (p.span(), p.text());
    for _ in 0..1_000 {
        assert_eq!(p.press(p.hit(0, 7), Word), Err(SelectionError::Full));
    }
    assert_eq!(p.anchors(), HOST_ANCHORS);
    assert_eq!((p.span(), p.text()), (span, text));
    p.release();
}

#[test]
fn selection_and_view_anchor_still_track_with_the_placement_cap_reached() {
    let mut p = Pane::new(4, 20);
    p.feed("hello world");
    assert_eq!(fill_placements(&mut p), MAX_ANCHORS - HOST_ANCHORS);
    p.press(p.hit(0, 1), Word)
        .expect("a press with the placement cap reached");
    let at = p.cell(0, 0);
    let screen = p.rig.screens_mut().get_mut(ScreenKey::Primary);
    screen
        .track_host(at, AnchorPolicy::ClampOnChange)
        .expect("the view anchor");
    assert!(screen.track(at, AnchorPolicy::DropOnChange).is_err());
    p.release();
}

#[test]
fn a_scroll_flood_with_a_held_selection_keeps_four_anchors() {
    let mut p = Pane::new(24, 80);
    p.budget_lines(500);
    p.lines(30, "some words ");
    p.press(p.hit(5, 0), Word).expect("a press");
    let (mut held, mut cleared) = (0_u32, false);
    for _ in 0..1_000 {
        p.lines(50, "w");
        let r = p.sync();
        if cleared {
            assert_eq!((r, p.anchors()), (Synced::Cleared, 0));
        } else if r == Synced::Cleared {
            assert_eq!(p.anchors(), 0);
            cleared = true;
        } else {
            held += 1;
            assert_eq!(p.anchors(), 4, "while the selection is on kept lines");
            let (a, _) = p.span().expect("a span");
            assert!(a.line >= p.first_line());
        }
    }
    assert!(held > 5, "the selection was held for a while: {held}");
    assert!(cleared, "and it was pruned at the floor");
    p.release();
}

#[test]
fn ed3_spam_while_selected_clears_once_and_leaks_nothing() {
    let mut p = Pane::new(5, 20);
    for round in 0..200 {
        p.lines(8, "r");
        p.settle();
        p.press(p.stored_hit(0, 0), Word).expect("a press");
        p.feed("\x1b[3J");
        let r = p.sync();
        assert!(
            matches!(r, Synced::Cleared | Synced::Clamped),
            "{round}: {r:?}"
        );
        p.release();
        assert_eq!(p.anchors(), 0, "round {round}");
    }
}

#[test]
fn ris_clears_a_selection_on_the_live_grid() {
    let mut p = Pane::new(4, 20);
    p.feed("hello world");
    p.press(p.hit(0, 1), Word).expect("a press");
    p.feed("\x1bc");
    assert_eq!(p.sync(), Synced::Cleared);
    assert_eq!(p.anchors(), 0);
}

#[test]
fn an_alternate_screen_toggle_storm_releases_every_time() {
    let mut p = Pane::new(4, 20);
    p.feed("hello world");
    for round in 0..1_000 {
        p.press(p.hit(0, 1), Word).expect("a press");
        p.feed("\x1b[?1049h");
        let set = p.rig.screens_mut();
        let sel = p.sel.as_mut().expect("a selection");
        assert_eq!(sel.sync(set, ScreenKey::Alternate), Synced::Cleared);
        assert_eq!(p.anchors(), 0, "round {round}");
        p.feed("\x1b[?1049l");
    }
}

#[test]
fn a_resize_storm_keeps_the_selection_valid_or_cleared() {
    let mut p = Pane::new(8, 30);
    p.lines(60, "storm text ");
    let mut seed = 0x9E37_79B9_u32;
    let mut next = move |n: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) % n
    };
    for i in 0..300 {
        if i % 37 == 0 {
            p.feed(if p.active() == ScreenKey::Primary {
                "\x1b[?1049h"
            } else {
                "\x1b[?1049l"
            });
            p.lines(5, "alt ");
        }
        let (rows, cols) = (2 + next(28) as u16, 2 + next(58) as u16);
        p.rig.set_pull_history(next(2) == 0);
        p.rig.resize(rows, cols).expect("a resize");
        if p.sel
            .as_ref()
            .is_none_or(|s| s.span().is_none() && !s.has_origin())
        {
            let size = p.screen().size();
            let h = p.hit(
                next(u32::from(size.rows)) as u16,
                next(u32::from(size.cols)) as u16,
            );
            let g = [Char, Word, Line][next(3) as usize];
            let _ = p.press(h, g);
        }
        if p.sel.is_some() {
            let r = p.sync();
            let held = p.sel.as_ref().expect("a selection").anchors().count();
            if r == Synced::Cleared {
                assert_eq!((held, p.span()), (0, None), "step {i}");
            } else if let Some((a, b)) = p.span() {
                assert!(a <= b && a.line >= p.first_line(), "step {i}: {a:?} {b:?}");
            }
            assert_eq!(p.anchors(), held, "step {i}");
        }
    }
    p.release();
    assert_eq!(p.anchors(), 0);
}

#[test]
fn hostile_hits_never_panic() {
    let mut p = Pane::history();
    p.budget_lines(2);
    p.lines(5, "x");
    p.settle();
    let deleted = {
        p.feed("\x1b[3;1Hdoomed");
        let uid = p.screen().row_uid(2);
        p.feed("\x1b[3;1H\x1b[M");
        uid
    };
    let first = p.first_line();
    assert!(LineId::ORIGIN < first, "the history was pruned");
    let positions = [
        p.cell(1, 0),
        Pos {
            line: LineId::ORIGIN,
            off: 0,
        },
        Pos {
            line: LineId::ORIGIN.saturating_add(u64::MAX),
            off: u32::MAX,
        },
        Pos {
            line: first,
            off: u32::MAX,
        },
    ];
    let uids = [None, p.screen().row_uid(0), deleted];
    let epochs = [p.screen().live_epoch(), u64::MAX];
    let mut accepted = 0_u32;
    for col in [0, 1, 10_000, usize::MAX] {
        for pos in positions {
            for uid in uids {
                for epoch in epochs {
                    for g in [Char, Word, Line] {
                        let hit = Hit::new(usize::MAX, col, uid, pos, epoch);
                        if let Ok(sel) = Selection::start(
                            p.rig.screens_mut(),
                            ScreenKey::Primary,
                            hit,
                            g,
                            &mut p.cache,
                        ) {
                            accepted += 1;
                            let mut sel = sel;
                            let _ = sel.extend(p.rig.screens_mut(), hit, g, &mut p.cache);
                            assert!(sel.anchors().count() <= 4);
                            if let Some((a, b)) = sel.span() {
                                assert!(a <= b);
                            }
                            sel.release(p.rig.screens_mut());
                        }
                        assert_eq!(p.anchors(), 0, "nothing leaks from {hit:?} {g:?}");
                    }
                }
            }
        }
    }
    assert!(accepted > 0, "some forged hits are legitimate");
}

#[test]
fn a_word_press_on_a_corrupt_block_degrades_to_the_cell() {
    let mut p = Pane::new(3, 20).small_blocks();
    p.lines(40, "x");
    p.settle();
    p.rig
        .screens_mut()
        .get_mut(ScreenKey::Primary)
        .frozen_mut()
        .debug_corrupt_block(0);
    p.lines(16, "z");
    p.settle();
    p.press(p.stored_hit(0, 0), Word).expect("a press");
    let g = [Word, Line, Char];
    for g in g {
        let h = p.stored_hit(0, 1);
        assert!(p.extend(h, g).is_ok(), "{g:?}");
        let _ = p.sync();
    }
    p.release();
}

#[test]
fn a_selection_is_plain_send_and_sync_data() {
    fn is<T: Send + Sync>() {}
    is::<Selection>();
    is::<Hit>();
    is::<Bounds>();
    is::<Synced>();
    is::<SelectionError>();
    is::<Granularity>();
}

#[test]
fn a_wrap_flag_edit_under_an_end_does_not_panic() {
    let mut p = Pane::new(4, 10);
    p.feed(&"a".repeat(25));
    p.press(p.hit(2, 3), Char).expect("a press");
    p.extend(p.hit(1, 4), Char).expect("a step");
    p.rig
        .screens_mut()
        .get_mut(ScreenKey::Primary)
        .grid_mut()
        .set_row_flags(0, RowFlags::EMPTY);
    let r = p.sync();
    if let Some((a, b)) = p.span() {
        assert!(a <= b);
    }
    let n = p.anchors();
    assert!(n == 0 || n == 4, "{r:?} {n}");
    p.release();
    assert_eq!(p.anchors(), 0);
}

#[test]
fn sync_leaves_a_large_registry_and_the_span_alone() {
    let mut p = Pane::new(24, 80);
    p.feed("hello world");
    p.press(p.hit(0, 1), Word).expect("a press");
    let at = p.cell(0, 0);
    let screen = p.rig.screens_mut().get_mut(ScreenKey::Primary);
    for _ in 0..24_000 {
        screen
            .track(at, AnchorPolicy::DropOnChange)
            .expect("a placement");
    }
    let span = p.span();
    assert_eq!(p.anchors(), 24_004);
    for _ in 0..10_000 {
        assert_eq!(p.sync(), Synced::Unchanged);
    }
    assert_eq!((p.anchors(), p.span()), (24_004, span));
    p.release();
    assert_eq!(p.anchors(), 24_000);
}
