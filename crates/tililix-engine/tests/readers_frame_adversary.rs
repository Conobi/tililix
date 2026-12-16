//! Hostile sizes and arguments: errors are values, the frame is left as it was, nothing panics.

mod frame_support;

use frame_support::*;
use tililix_engine::readers::frame::{CaptureError, Frame, ViewRequest};

#[test]
fn a_zero_window_is_an_error_and_changes_nothing() {
    let mut rig = Rig::new(6, 8);
    rig.write(1, 0, "keep");
    let mut frame = Frame::new();
    rig.capture(&mut frame);
    let before = (
        snap(&frame),
        side_snap(&frame),
        frame.generation(),
        *frame.last_report(),
    );
    let refused = frame.begin(rig.inputs(), ViewRequest::follow(0)).err();
    assert_eq!(refused, Some(CaptureError::ZeroWindow));
    let after = (
        snap(&frame),
        side_snap(&frame),
        frame.generation(),
        *frame.last_report(),
    );
    assert_eq!(before, after);
}

#[test]
fn a_window_over_the_cell_cap_is_refused_and_changes_nothing() {
    let mut small = Rig::new(10, 10);
    let mut big = Rig::new(11, 10);
    let mut frame = Frame::with_cell_cap(100);
    small.capture(&mut frame); // 100 cells: exactly the cap is accepted
    let before = (
        snap(&frame),
        side_snap(&frame),
        frame.generation(),
        *frame.last_report(),
    );
    let refused = frame.begin(big.inputs(), ViewRequest::follow(11)).err();
    assert_eq!(refused, Some(CaptureError::TooLarge { rows: 11, cols: 10 }));
    let after = (
        snap(&frame),
        side_snap(&frame),
        frame.generation(),
        *frame.last_report(),
    );
    assert_eq!(before, after);
    let mut fresh = Frame::with_cell_cap(99);
    let refused = fresh.begin(small.inputs(), ViewRequest::follow(10)).err();
    assert_eq!(refused, Some(CaptureError::TooLarge { rows: 10, cols: 10 }));
    assert_eq!(
        (fresh.rows(), fresh.generation(), fresh.memory_bytes()),
        (0, 0, 0)
    );
}

#[test]
fn the_hard_cell_cap_refuses_a_real_engine_over_it_whatever_the_frames_own_cap() {
    // 4096 x 2049 = 8,392,704 cells: 4,096 over 8 Mi.
    let mut rig = Rig::new(4096, 2049);
    let mut frame = Frame::with_cell_cap(usize::MAX);
    let refused = frame.begin(rig.inputs(), ViewRequest::follow(4096)).err();
    assert_eq!(
        refused,
        Some(CaptureError::TooLarge {
            rows: 4096,
            cols: 2049
        })
    );
    assert_eq!(
        frame.memory_bytes(),
        0,
        "nothing was allocated for a refused window"
    );
}

use tililix_engine::readers::frame::RowPlan;

#[test]
fn a_refused_capture_leaves_the_frame_incremental() {
    let mut rig = Rig::new(10, 10);
    let mut big = Rig::new(11, 10);
    let mut frame = Frame::with_cell_cap(100);
    rig.capture(&mut frame);
    assert!(frame.begin(rig.inputs(), ViewRequest::follow(0)).is_err());
    assert!(frame.begin(big.inputs(), ViewRequest::follow(11)).is_err());
    let report = rig.capture(&mut frame);
    assert!(!report.full, "a refusal must not cost the frame its rows");
    assert_eq!(report.rows_kept, 10);
}

#[test]
fn a_younger_engine_makes_the_next_capture_full() {
    // Two engines built the same way hand out the same row uids from 1. A frame that last saw
    // the older one has a `seen` the younger one's clock has not reached: nothing about its rows
    // may be reused, even though every uid matches and every stamp is old.
    let mut old = Rig::new(6, 8);
    for r in 0..6 {
        old.write(r, 0, "old old");
    }
    let mut frame = Frame::new();
    for _ in 0..6 {
        old.capture(&mut frame);
    }
    let mut young = Rig::new(6, 8);
    for r in 0..6 {
        young.write(r, 0, "young!!");
    }
    let report = young.capture(&mut frame);
    assert!(report.full, "the clock went backwards");
    assert_eq!(snap(&frame), young.truth());
    let text: String = frame
        .row(0)
        .cells()
        .iter()
        .filter_map(|c| c.scalar())
        .collect();
    assert_eq!(text, "young!!");
    assert!(!young.capture(&mut frame).full, "and it recovers at once");
}

#[test]
fn a_flood_of_scrolls_between_captures_stays_correct_and_flat() {
    let mut rig = Rig::new(24, 80);
    let mut frame = Frame::new();
    rig.capture(&mut frame);
    let mut flat = 0;
    // First stretch: a capture only every 50 scrolls. More than 24 scrolls replace every row object, so
    // the capture keeps and moves nothing and copies all 24 rows.
    for i in 0..5_000_u32 {
        rig.scroll_up(1);
        rig.write(23, 0, &format!("line {i}"));
        if i % 50 == 49 {
            let report = rig.capture(&mut frame);
            assert_eq!(
                (report.rows_kept, report.rows_moved, report.rows_copied),
                (0, 0, 24),
                "iteration {i}: fifty scrolls rotate every row out"
            );
            assert_eq!(snap(&frame), rig.truth(), "iteration {i}");
        }
        if i == 199 {
            flat = frame.memory_bytes();
        }
    }
    // Second stretch: a capture every 7 scrolls: 7 new rows are copied and the other 17 are moved.
    for i in 0..700_u32 {
        rig.scroll_up(1);
        rig.write(23, 0, &format!("more {i}"));
        if i % 7 == 6 {
            let report = rig.capture(&mut frame);
            assert_eq!(
                (report.rows_kept, report.rows_moved, report.rows_copied),
                (0, 17, 7),
                "iteration {i}"
            );
        }
    }
    rig.capture(&mut frame);
    assert_eq!(snap(&frame), rig.truth());
    assert_eq!(
        frame.memory_bytes(),
        flat,
        "memory grew with the number of scrolls"
    );
}

#[test]
fn a_scroll_by_ten_moves_fourteen_rows_and_copies_ten() {
    let mut rig = Rig::new(24, 40);
    for r in 0..24 {
        rig.write(r, 0, &format!("row {r}"));
    }
    let mut frame = Frame::new();
    rig.capture(&mut frame);
    rig.scroll_up(10);
    let report = rig.capture(&mut frame);
    assert_eq!(
        (report.rows_kept, report.rows_moved, report.rows_copied),
        (0, 14, 10)
    );
    assert!(matches!(frame.row_plan()[0], RowPlan::Move { from: 10 }));
    assert_eq!(snap(&frame), rig.truth());
}

#[test]
fn a_frame_released_before_every_capture_is_always_right() {
    let mut rig = Rig::new(6, 8);
    let mut frame = Frame::new();
    for i in 0..50_u32 {
        rig.write(i as u16 % 6, 0, &format!("{i}"));
        frame.release();
        let report = rig.capture(&mut frame);
        assert!(report.full);
        assert_eq!(snap(&frame), rig.truth());
    }
}

#[test]
fn a_hostile_scramble_is_still_a_correct_frame() {
    // A long run of alternating insert and delete at both ends permutes every row object.
    let mut rig = Rig::new(40, 16);
    for r in 0..40 {
        rig.write(r, 0, &format!("r{r}"));
    }
    let mut frame = Frame::new();
    rig.capture(&mut frame);
    for i in 0..400_u16 {
        rig.insert_lines(i % 40, 1 + i % 7);
        rig.delete_lines((i * 13) % 40, 1 + i % 5);
        if i % 9 == 0 {
            rig.capture(&mut frame);
            assert_eq!(snap(&frame), rig.truth(), "step {i}");
        }
    }
    rig.capture(&mut frame);
    assert_eq!(snap(&frame), rig.truth());
}
