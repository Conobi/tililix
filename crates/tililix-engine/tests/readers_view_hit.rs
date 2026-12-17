//! Hit-testing on a frame: pos_at/cell_at, spans, view lines, hit_at, visible_span. The offset arithmetic is selection's and tested there.

mod view_support;
use tililix_engine::readers::view::Place;
use tililix_engine::storage::{LineId, Pos};
use view_support::*;

fn follow_frame(rows: u16, cols: u16, text: &[&str]) -> VRig {
    let mut v = VRig::new(rows, cols);
    for t in text {
        v.line(t);
    }
    v.capture();
    v
}

/// Catches: pos_at ignoring the row's start (wrapped rows would all name offsets from 0).
#[test]
fn pos_at_adds_the_columns_to_the_rows_start() {
    let mut v = VRig::new(6, 10);
    v.line(&"a".repeat(25)); // rows start at 0, 10, 20
    v.capture();
    let line = v.frame.row(0).key().unwrap().line;
    assert_eq!(v.frame.pos_at(0, 3), Some(Pos { line, off: 3 }));
    assert_eq!(v.frame.pos_at(1, 3), Some(Pos { line, off: 13 }));
    assert_eq!(v.frame.pos_at(2, 9), Some(Pos { line, off: 29 }));
    assert_eq!(v.frame.pos_at(6, 0), None);
    assert_eq!(v.frame.pos_at(0, 10), None);
}

#[test]
fn a_spacer_head_names_the_first_cell_of_the_next_row() {
    let mut v = VRig::new(4, 5);
    v.line("abcd日x");
    v.capture();
    let head = v.frame.pos_at(0, 4).unwrap();
    let next = v.frame.pos_at(1, 0).unwrap();
    assert_eq!(head, next);
    assert_eq!(v.frame.cell_at(head), Place::At { row: 1, col: 0 });
}

/// Catches: cell_at disagreeing with pos_at on any visible cell (the frame would select what it did not draw).
#[test]
fn pos_at_then_cell_at_is_the_identity_for_visible_cells() {
    let mut v = VRig::new(8, 7);
    v.line("short");
    v.line(&"w".repeat(20));
    v.line("");
    v.line("日本語日本語日本語");
    v.line("end");
    v.capture();
    let (rows, cols) = v.frame.size();
    for r in 0..rows {
        for c in 0..cols {
            let Some(p) = v.frame.pos_at(r, c) else {
                continue;
            };
            let wide_head =
                v.frame.row(r).cells()[c].wide() == tililix_engine::storage::Wide::SpacerHead;
            match v.frame.cell_at(p) {
                Place::At { row, col } if !wide_head => assert_eq!((row, col), (r, c), "{p:?}"),
                Place::At { row, col } => {
                    assert_eq!((row, col), (r + 1, 0), "a head names the next row")
                }
                other => panic!("({r},{c}) {p:?} -> {other:?}"),
            }
        }
    }
}

#[test]
fn positions_outside_the_frame_are_above_below_or_a_gap() {
    let mut v = VRig::new(4, 20);
    v.lines(60, "row ");
    v.settle();
    let a = v.anchor_on_line(10);
    v.capture_at(a, 4);
    let first = v.frame.row(0).key().unwrap().line;
    assert_eq!(
        v.frame.cell_at(Pos {
            line: LineId::ORIGIN,
            off: 0
        }),
        Place::Above
    );
    assert_eq!(
        v.frame.cell_at(Pos {
            line: first.saturating_add(100),
            off: 0
        }),
        Place::Below
    );
    assert!(matches!(
        v.frame.cell_at(Pos {
            line: first,
            off: 3
        }),
        Place::At { row: 0, col: 3 }
    ));
    assert_eq!(v.frame.view_lines(), Some((first, first.saturating_add(3))));
}

#[test]
fn a_corrupt_block_between_keyed_rows_is_a_gap() {
    let mut v = VRig::new(4, 20);
    v.lines(80, "row ");
    v.settle();
    v.h.s.frozen_mut().debug_corrupt_block(1);
    v.h.lines(16, "z");
    v.settle();
    let a = v.anchor_on_line(0);
    v.capture_at(a, 24);
    let first_bad = (0..24)
        .find(|&r| v.frame.row(r).kind() == tililix_engine::readers::frame::RowKind::Corrupt)
        .unwrap();
    assert_eq!(v.frame.pos_at(first_bad, 0), None);
    let before = v.frame.row(first_bad - 1).key().unwrap();
    let after_row = (first_bad..24)
        .find(|&r| v.frame.row(r).key().is_some())
        .unwrap();
    let after = v.frame.row(after_row).key().unwrap();
    let mid = Pos {
        line: before.line.saturating_add(1),
        off: 0,
    };
    assert!(
        mid < Pos {
            line: after.line,
            off: after.start
        }
    );
    assert_eq!(v.frame.cell_at(mid), Place::Gap);
}

#[test]
fn a_span_between_two_positions_is_clamped_ordered_and_inclusive() {
    // history above the frame, so that `LineId::ORIGIN` lies above its first row
    let mut v = VRig::new(5, 10);
    v.lines(10, "x");
    for t in ["one", "two", "three"] {
        v.line(t);
    }
    v.capture();
    let p = |r, c| v.frame.pos_at(r, c).unwrap();
    assert_eq!(
        v.frame.visible_span_between(p(0, 1), p(1, 2)),
        Some(((0, 1), (1, 2)))
    );
    assert_eq!(
        v.frame.visible_span_between(p(1, 2), p(0, 1)),
        Some(((0, 1), (1, 2))),
        "either order"
    );
    assert_eq!(
        v.frame.visible_span_between(p(2, 4), p(2, 4)),
        Some(((2, 4), (2, 4))),
        "one cell"
    );
    let above = Pos {
        line: LineId::ORIGIN,
        off: 0,
    };
    let below = Pos {
        line: LineId::ORIGIN.saturating_add(u64::MAX / 2),
        off: 0,
    };
    assert_eq!(
        v.frame.visible_span_between(above, p(0, 2)),
        Some(((0, 0), (0, 2)))
    );
    assert_eq!(
        v.frame.visible_span_between(p(4, 2), below).map(|s| s.1),
        Some((4, 9))
    );
    assert_eq!(
        v.frame.visible_span_between(above, above),
        None,
        "both ends on the same side"
    );
    assert_eq!(v.frame.visible_span_between(below, below), None);
}

#[test]
fn a_span_end_on_half_a_wide_character_takes_all_of_it() {
    let v = follow_frame(3, 8, &["a日b"]);
    let tail = v.frame.pos_at(0, 2).unwrap(); // the right half of 日
    let head = v.frame.pos_at(0, 1).unwrap();
    assert_eq!(
        v.frame.visible_span_between(tail, tail),
        Some(((0, 1), (0, 2)))
    );
    assert_eq!(
        v.frame.visible_span_between(head, head),
        Some(((0, 1), (0, 2)))
    );
}

/// Catches: an off-by-one at the grid edge (a span that touches the last column or row).
#[test]
fn every_pair_of_cells_gives_the_span_between_them() {
    let v = follow_frame(3, 4, &["abcd", "ef", "ghij"]);
    let (rows, cols) = v.frame.size();
    let cells: Vec<(usize, usize)> = (0..rows)
        .flat_map(|r| (0..cols).map(move |c| (r, c)))
        .collect();
    for &a in &cells {
        for &b in &cells {
            let (pa, pb) = (
                v.frame.pos_at(a.0, a.1).unwrap(),
                v.frame.pos_at(b.0, b.1).unwrap(),
            );
            let want = if a <= b { (a, b) } else { (b, a) };
            assert_eq!(
                v.frame.visible_span_between(pa, pb),
                Some(want),
                "{a:?} {b:?}"
            );
        }
    }
}

#[test]
fn hit_tests_work_with_the_terminal_locked_by_another_thread() {
    let v = follow_frame(4, 10, &["lock", "free"]);
    let held = tililix_engine::sync::Mutex::new(());
    let _guard = tililix_engine::sync::lock(&held);
    let frame = &v.frame;
    std::thread::scope(|s| {
        s.spawn(|| assert!(frame.pos_at(0, 0).is_some() && frame.view_lines().is_some()))
            .join()
            .unwrap();
    });
}

#[test]
fn hit_at_carries_the_row_identity_for_live_rows_and_none_for_frozen_ones() {
    let mut v = follow_frame(4, 10, &["live", "row"]);
    let hit = v.frame.hit_at(0, 2).expect("a hit");
    assert_eq!((hit.row, hit.col), (0, 2));
    assert_eq!(hit.pos, v.frame.pos_at(0, 2).unwrap());
    assert!(hit.uid.is_some(), "a live row has an identity");
    assert_eq!(hit.frame_live_epoch, v.frame.live_epoch());
    assert!(v.frame.hit_at(4, 0).is_none() && v.frame.hit_at(0, 10).is_none());
    v.lines(60, "row ");
    v.settle();
    let a = v.anchor_on_line(10);
    v.capture_at(a, 4);
    assert_eq!(
        v.frame.hit_at(1, 1).expect("a hit").uid,
        None,
        "frozen rows have no identity"
    );
}

/// Catches: a hit that does not say which screen's frame it came from.
#[test]
fn hit_at_names_the_screen_of_its_frame() {
    let v = follow_frame(3, 10, &["abc"]);
    let hit = v.frame.hit_at(0, 1).expect("a hit");
    assert_eq!(hit.screen, Some(v.frame.screen_key()));
}
