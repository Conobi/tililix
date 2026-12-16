//! Capture behaviour of `Frame` against a real screen set.

mod frame_support;

use frame_support::*;
use tililix_engine::readers::frame::{Frame, RowKind, RowPlan};
use tililix_engine::storage::{Color, Style};

#[test]
fn the_first_capture_is_full_and_copies_every_cell() {
    let mut rig = Rig::new(24, 80);
    rig.write(3, 0, "hello");
    let mut frame = Frame::new();
    let report = rig.capture(&mut frame);
    assert!(report.full && report.changed);
    assert_eq!(
        (report.rows_copied, report.rows_moved, report.rows_kept),
        (24, 0, 0)
    );
    assert_eq!(report.cells_copied, 24 * 80);
    assert_eq!(frame.size(), (24, 80));
    assert_eq!((frame.rows(), frame.cols()), (24, 80));
    assert_eq!(snap(&frame), rig.truth());
    assert!(frame.row_plan().iter().all(|step| *step == RowPlan::Copy));
    let text: String = frame
        .row(3)
        .cells()
        .iter()
        .take(5)
        .filter_map(|cell| cell.scalar())
        .collect();
    assert_eq!(text, "hello");
    assert!((0..24).all(|r| frame.row(r).kind() == RowKind::Live));
    assert!(frame.generation() > 0);
    assert_eq!(frame.row_ids().len(), 24);
}

#[test]
fn a_follow_frame_has_the_engines_size_whatever_the_window_says() {
    let mut rig = Rig::new(6, 8);
    let mut frame = Frame::new();
    let request = tililix_engine::readers::frame::ViewRequest::follow(40);
    frame.begin(rig.inputs(), request).unwrap().complete();
    assert_eq!(frame.size(), (6, 8));
    assert_eq!(snap(&frame), rig.truth());
}

#[test]
fn keyed_rows_are_in_reading_order() {
    let mut rig = Rig::new(6, 8);
    rig.set_wrap(1, true);
    rig.set_wrap(2, true);
    rig.scroll_up(1);
    let mut frame = Frame::new();
    rig.capture(&mut frame);
    let keys: Vec<(u64, u32)> = (0..6)
        .map(|r| {
            let key = frame.row(r).key().expect("a live row has a key");
            (key.line.get(), key.start)
        })
        .collect();
    assert!(keys.windows(2).all(|pair| pair[0] <= pair[1]), "{keys:?}");
    assert!(
        keys.windows(2).any(|pair| pair[0].0 == pair[1].0),
        "a wrapped chain shares a line"
    );
}

#[test]
fn the_cursor_is_on_the_frame_only_when_it_is_inside_the_grid() {
    let mut rig = Rig::new(4, 8);
    let mut frame = Frame::new();
    rig.cursor.row = 2;
    rig.cursor.col = 7;
    rig.cursor.blinking = true;
    rig.capture(&mut frame);
    let cursor = frame.cursor().expect("inside the grid");
    assert_eq!((cursor.row, cursor.col, cursor.blinking), (2, 7, true));
    for (row, col) in [(4, 0), (0, 8), (u16::MAX, u16::MAX)] {
        rig.cursor.row = row;
        rig.cursor.col = col;
        rig.capture(&mut frame);
        assert_eq!(frame.cursor(), None, "cursor at {row},{col}");
    }
}

#[test]
fn cells_resolve_through_the_frames_own_snapshot_even_after_the_tables_reset() {
    let mut rig = Rig::new(4, 8);
    let style = rig.style(4);
    let _ = rig.screen().grid_mut().put_ascii(0, 0, b"x", style, NONE);
    {
        let (screen, tables) = rig.set.split_active();
        let _ = screen
            .grid_mut()
            .put_cluster(tables, 1, 0, "e\u{301}", 1, D, NONE);
    }
    let mut frame = Frame::new();
    rig.capture(&mut frame);
    let want = Style {
        fg: Color::Palette(4),
        ..Style::default()
    };
    let styled = frame.row(0).cells()[0];
    let cluster = frame.row(1).cells()[0];
    assert_eq!(frame.style(0, styled.style()), want);
    assert_eq!(frame.cluster(1, &cluster), "e\u{301}");
    assert_eq!(
        frame.cluster(0, &styled),
        "",
        "a scalar cell has no cluster text"
    );
    // The engine's tables are reset and another style takes the freed id; the frame still
    // answers from the snapshot it took in the same lock hold as its rows.
    rig.set.tables_mut().reset();
    let other = rig.style(9);
    assert_eq!(
        other,
        styled.style(),
        "the fixture must make the id collide"
    );
    assert_eq!(frame.style(0, styled.style()), want);
    assert_eq!(frame.cluster(1, &cluster), "e\u{301}");
    // Rows and styles past the end are defaults, not panics.
    assert_eq!(frame.style(99, styled.style()), Style::default());
    assert_eq!(frame.cluster(99, &cluster), "");
}

#[test]
fn a_frame_can_be_read_from_another_thread() {
    let mut rig = Rig::new(6, 8);
    rig.write(2, 0, "shared");
    let mut frame = Frame::new();
    rig.capture(&mut frame);
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            frame
                .row(2)
                .cells()
                .iter()
                .filter(|c| c.scalar().is_some())
                .count()
        });
        assert_eq!(reader.join().unwrap(), 6);
    });
}

use tililix_engine::readers::frame::{CaptureReport, ViewRequest};
use tililix_engine::storage::ScreenKey;

fn counts(report: &CaptureReport) -> (u32, u32, u32) {
    (report.rows_kept, report.rows_moved, report.rows_copied)
}

/// A frame that has captured once, on a screen with a text row in every row.
fn warmed(rows: u16, cols: u16) -> (Rig, Frame) {
    let mut rig = Rig::new(rows, cols);
    for r in 0..rows {
        rig.write(r, 0, &format!("row {r}"));
    }
    let mut frame = Frame::new();
    rig.capture(&mut frame);
    (rig, frame)
}

#[test]
fn an_idle_capture_copies_nothing() {
    let (mut rig, mut frame) = warmed(24, 80);
    let generation = frame.generation();
    let report = rig.capture(&mut frame);
    assert!(!report.full && !report.changed);
    assert_eq!(counts(&report), (24, 0, 0));
    assert_eq!(report.cells_copied, 0);
    assert_eq!(frame.generation(), generation);
    assert_eq!(frame.rows_changed_since(generation).count(), 0);
    assert!(frame.row_plan().iter().all(|step| *step == RowPlan::Keep));
    assert_eq!(snap(&frame), rig.truth());
}

#[test]
fn one_changed_row_is_the_only_row_copied() {
    let (mut rig, mut frame) = warmed(24, 80);
    let before = frame.generation();
    rig.write(5, 0, "changed");
    let report = rig.capture(&mut frame);
    assert!(!report.full && report.changed);
    assert_eq!(counts(&report), (23, 0, 1));
    assert_eq!(report.cells_copied, 80);
    assert_eq!(frame.rows_changed_since(before).collect::<Vec<_>>(), [5]);
    assert_eq!(frame.row_generation(5), frame.generation());
    assert!(
        frame.row_generation(4) <= before,
        "an untouched row keeps its old stamp"
    );
    assert_eq!(snap(&frame), rig.truth());
}

#[test]
fn a_row_changed_in_place_after_the_capture_is_copied_not_kept() {
    // The held row has the right uid but a stamp newer than the frame's `seen`.
    let (mut rig, mut frame) = warmed(6, 8);
    rig.write(2, 0, "ZZZZZZZZ");
    let report = rig.capture(&mut frame);
    assert_eq!(report.rows_copied, 1);
    let text: String = frame
        .row(2)
        .cells()
        .iter()
        .filter_map(|c| c.scalar())
        .collect();
    assert_eq!(text, "ZZZZZZZZ");
}

#[test]
fn scroll_one_line_copies_one_row() {
    for (rows, cols) in [(24, 80), (80, 300)] {
        let (mut rig, mut frame) = warmed(rows, cols);
        rig.scroll_up(1);
        let report = rig.capture(&mut frame);
        assert!(!report.full && report.changed);
        assert_eq!(
            counts(&report),
            (0, u32::from(rows) - 1, 1),
            "{rows}x{cols}: a one-line scroll moves every other row and copies the new one"
        );
        assert_eq!(report.cells_copied, u64::from(cols));
        assert!(matches!(frame.row_plan()[0], RowPlan::Move { from: 1 }));
        assert_eq!(frame.row_plan()[usize::from(rows) - 1], RowPlan::Copy);
        assert_eq!(snap(&frame), rig.truth());
        rig.scroll_down(1);
        let report = rig.capture(&mut frame);
        assert_eq!(
            counts(&report),
            (0, u32::from(rows) - 1, 1),
            "{rows}x{cols} down"
        );
        assert_eq!(snap(&frame), rig.truth());
    }
}

#[test]
fn insert_and_delete_lines_move_the_rows_below_and_copy_the_blank_ones() {
    // Full-width IL/DL replace the n rows that leave (the bottom ones for IL, the n at `at` for DL)
    // by fresh rows and rotate the slot table: survivors keep uid and stamp, so they are moved.
    // No row here carries a wrap flag, so IL/DL's chain reset stamps nothing else.
    for n in [2_u16, 5, 17] {
        let (mut rig, mut frame) = warmed(24, 40);
        rig.insert_lines(5, n);
        let report = rig.capture(&mut frame);
        assert_eq!(
            counts(&report),
            (5, 24 - 5 - u32::from(n), u32::from(n)),
            "IL {n}"
        );
        assert_eq!(snap(&frame), rig.truth(), "IL {n}");
        // DL at the same row removes exactly the blank rows IL opened: the rows above are kept,
        // the rows below move back up, and the n rows that enter at the bottom are copied.
        rig.delete_lines(5, n);
        let report = rig.capture(&mut frame);
        assert_eq!(
            counts(&report),
            (5, 24 - 5 - u32::from(n), u32::from(n)),
            "DL {n}"
        );
        assert_eq!(snap(&frame), rig.truth(), "DL {n}");
    }
}

#[test]
fn a_row_whose_key_moved_is_stamped_without_being_copied() {
    // Wrapping row 3 joins row 4 to its line. Row 4's text is unchanged but its key (line, offset)
    // is not, and line ids count hard rows, so every row below row 4 renumbers too: rows 4..=7 are
    // kept, uncopied and stamped; only row 3 (its flag changed, so the grid stamped it) is copied.
    let (mut rig, mut frame) = warmed(8, 16);
    let before = frame.generation();
    let old_key = frame.row(4).key();
    rig.set_wrap(3, true);
    let report = rig.capture(&mut frame);
    assert_eq!(report.rows_copied, 1, "only row 3 is copied");
    assert_eq!(report.rows_kept, 7);
    assert_ne!(frame.row(4).key(), old_key);
    for r in 4..8 {
        assert_eq!(frame.row_plan()[r], RowPlan::Keep, "row {r}");
        assert_eq!(
            frame.row_generation(r),
            frame.generation(),
            "row {r}: a moved key is a change"
        );
    }
    assert_eq!(
        frame.rows_changed_since(before).collect::<Vec<_>>(),
        (3..8).collect::<Vec<_>>()
    );
    assert!(
        frame.row_generation(2) <= before,
        "rows above the chain are untouched"
    );
    assert_eq!(snap(&frame), rig.truth());
}

#[test]
fn a_screen_switch_is_a_full_capture() {
    let (mut rig, mut frame) = warmed(6, 8);
    rig.set.switch_to(ScreenKey::Alternate);
    rig.write(1, 0, "alt");
    let report = rig.capture(&mut frame);
    assert!(report.full);
    assert_eq!(frame.screen_key(), ScreenKey::Alternate);
    assert_eq!(snap(&frame), rig.truth());
}

#[test]
fn leaving_and_returning_to_a_screen_is_a_full_capture() {
    // The frame saw the primary screen, the host went to the alternate screen and back between
    // two captures: both screens count uids from 1, so only the layout number tells them apart.
    let (mut rig, mut frame) = warmed(6, 8);
    rig.set.switch_to(ScreenKey::Alternate);
    rig.set.switch_to(ScreenKey::Primary);
    let report = rig.capture(&mut frame);
    assert!(report.full, "the layout generation moved");
    assert_eq!(snap(&frame), rig.truth());
}

#[test]
fn a_switch_back_that_collides_on_the_layout_number_is_still_full() {
    let (mut rig, mut frame) = warmed(6, 8);
    rig.set.switch_to(ScreenKey::Alternate);
    rig.write(0, 0, "ALT");
    rig.capture(&mut frame); // the frame holds the alternate screen, layout generation 1
    rig.set.switch_to(ScreenKey::Primary); // the primary screen's generation is now 1 as well
    let report = rig.capture(&mut frame);
    assert!(report.full, "same layout number, different screen");
    assert_eq!(frame.screen_key(), ScreenKey::Primary);
    assert_eq!(snap(&frame), rig.truth());
}

#[test]
fn a_size_change_is_a_full_capture() {
    let (_old, mut frame) = warmed(6, 8);
    let mut rig = Rig::new(5, 9);
    rig.write(0, 0, "new");
    let report = rig.capture(&mut frame);
    assert!(report.full);
    assert_eq!(frame.size(), (5, 9));
    assert_eq!(snap(&frame), rig.truth());
}

#[test]
fn a_dropped_pending_makes_the_next_capture_full() {
    let (mut rig, mut frame) = warmed(6, 8);
    // Control: an ordinary second capture is incremental, so the next assertion can fail.
    assert!(!rig.capture(&mut frame).full);
    let pending = frame.begin(rig.inputs(), ViewRequest::follow(6)).unwrap();
    drop(pending);
    rig.write(1, 0, "after");
    let report = rig.capture(&mut frame);
    assert!(report.full, "a half-done capture cannot be trusted");
    assert_eq!(snap(&frame), rig.truth());
    assert!(!rig.capture(&mut frame).full, "and the frame recovers");
}

#[test]
fn a_released_frame_captures_in_full_and_keeps_its_generation() {
    let (mut rig, mut frame) = warmed(6, 8);
    let generation = frame.generation();
    frame.release();
    assert_eq!(frame.memory_bytes(), 0);
    assert_eq!(frame.rows(), 0);
    let report = rig.capture(&mut frame);
    assert!(report.full && report.changed);
    assert!(frame.generation() > generation, "generations never go back");
    assert_eq!(snap(&frame), rig.truth());
}

#[test]
fn two_frames_are_independent() {
    let mut rig = Rig::new(8, 8);
    let (mut a, mut b) = (Frame::new(), Frame::new());
    rig.capture(&mut a);
    rig.write(2, 0, "two");
    rig.capture(&mut b);
    rig.write(5, 0, "five");
    let report_a = rig.capture(&mut a);
    let report_b = rig.capture(&mut b);
    assert_eq!(report_a.rows_copied, 2, "a never saw row 2 change");
    assert_eq!(report_b.rows_copied, 1, "b saw row 2 change, not row 5");
    assert_eq!(snap(&a), rig.truth());
    assert_eq!(snap(&b), rig.truth());
}

#[test]
fn the_row_ids_name_the_live_rows_and_follow_a_scroll() {
    let (mut rig, mut frame) = warmed(4, 8);
    let ids: Vec<_> = frame.row_ids().to_vec();
    rig.scroll_up(1);
    rig.capture(&mut frame);
    assert_eq!(
        &frame.row_ids()[..3],
        &ids[1..],
        "the rows moved, their ids moved with them"
    );
    assert_ne!(
        frame.row_ids()[3],
        ids[0],
        "the new bottom row is a different row"
    );
}

use tililix_engine::readers::frame::Colours;

#[test]
fn a_cursor_move_changes_the_frame_but_no_row() {
    let (mut rig, mut frame) = warmed(6, 8);
    let before = frame.generation();
    rig.cursor.row = 3;
    rig.cursor.col = 2;
    let report = rig.capture(&mut frame);
    assert!(report.changed && report.rows_copied == 0);
    assert!(frame.generation() > before);
    assert_eq!(frame.rows_changed_since(before).count(), 0);
    let cursor = frame.cursor().unwrap();
    assert_eq!((cursor.row, cursor.col), (3, 2));
}

#[test]
fn a_cursor_moving_outside_the_grid_changes_nothing_a_reader_draws() {
    let (mut rig, mut frame) = warmed(6, 8);
    rig.cursor.row = 40;
    rig.capture(&mut frame);
    let generation = frame.generation();
    rig.cursor.row = 41;
    let report = rig.capture(&mut frame);
    assert!(!report.changed);
    assert_eq!(frame.generation(), generation);
}

#[test]
fn modes_and_cell_size_changes_bump_the_generation_and_stamp_no_row() {
    let (mut rig, mut frame) = warmed(6, 8);
    let mut seen = frame.generation();
    rig.modes.reverse_video = true;
    rig.capture(&mut frame);
    assert!(frame.generation() > seen && frame.modes().reverse_video);
    seen = frame.generation();
    rig.cell_px = (9, 18);
    rig.capture(&mut frame);
    assert!(frame.generation() > seen);
    assert_eq!(frame.cell_px(), (9, 18));
    assert_eq!(frame.rows_changed_since(seen).count(), 0);
    seen = frame.generation();
    rig.capture(&mut frame);
    assert_eq!(
        frame.generation(),
        seen,
        "the same state again is no change"
    );
}

#[test]
fn the_colours_are_replaced_only_when_their_generation_moves() {
    let (mut rig, mut frame) = warmed(6, 8);
    let first = frame.colours() as *const Colours as usize;
    rig.capture(&mut frame);
    assert_eq!(
        frame.colours() as *const Colours as usize,
        first,
        "an idle capture keeps the copy"
    );
    let generation = frame.generation();
    rig.apply(&Op::Colours);
    let report = rig.capture(&mut frame);
    assert!(report.changed && frame.generation() > generation);
    assert_ne!(frame.colours() as *const Colours as usize, first);
    assert_eq!(frame.colours(), &rig.colours);
    assert_eq!(frame.rows_changed_since(generation).count(), 0);
}

#[test]
fn the_table_snapshot_is_retaken_only_when_the_tables_change() {
    let (mut rig, mut frame) = warmed(6, 8);
    assert!(
        !rig.capture(&mut frame).table_snapshot_taken,
        "idle: the snapshot is reused"
    );
    let generation = frame.generation();
    let _ = rig.style(77); // a new style: the tables' version moves, no row changes
    let report = rig.capture(&mut frame);
    assert!(report.table_snapshot_taken);
    assert_eq!(
        frame.generation(),
        generation,
        "a snapshot swap alone is not a change"
    );
    assert!(!report.changed);
    assert!(!rig.capture(&mut frame).table_snapshot_taken);
}

#[test]
fn a_style_interned_after_the_capture_does_not_leak_into_an_old_row() {
    let (mut rig, mut frame) = warmed(6, 8);
    let late = rig.style(200);
    let _ = rig.screen().grid_mut().put_ascii(0, 0, b"y", late, NONE);
    // Not captured yet: the frame still resolves through the old snapshot, so the id is unknown.
    let default = tililix_engine::storage::Style::default();
    assert_eq!(frame.style(0, late), default);
    rig.capture(&mut frame);
    assert_ne!(frame.style(0, late), default);
}
