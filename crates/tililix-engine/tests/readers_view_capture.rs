//! The viewport capture: what a scrolled frame shows, and what it does when history misbehaves.

mod view_support;
use tililix_engine::readers::frame::{CaptureError, Frame, RowId, RowKind, RowPlan, ViewRequest};
use tililix_engine::storage::{Color, Style};
use view_support::*;

fn scrolled(rows: u16, cols: u16, lines: usize) -> VRig {
    let mut v = VRig::new(rows, cols);
    v.lines(lines, "row ");
    v.settle();
    v
}

#[test]
fn a_scrolled_frame_shows_the_history_from_its_anchor_down() {
    let mut v = scrolled(4, 20, 60);
    let a = v.anchor_on_line(10);
    let report = v.capture_at(a, 6);
    assert!(report.full && report.changed && !report.needs_retry);
    assert_eq!(v.frame.size(), (6, 20));
    let text: Vec<_> = (0..6).map(|r| v.text(r)).collect();
    assert_eq!(
        text,
        ["row 10", "row 11", "row 12", "row 13", "row 14", "row 15"]
    );
    assert!(v.kinds().iter().all(|k| *k == RowKind::Frozen));
    assert_eq!(report.frozen_rows_filled, 6);
    assert_eq!(report.rows_copied, 0);
    for r in 0..6 {
        let key = v.frame.row(r).key().expect("a frozen row has a key");
        assert_eq!(key.line, v.first_line().saturating_add(10 + r as u64));
        assert_eq!(key.start, 0);
        assert!(matches!(v.frame.row(r).id(), RowId::Frozen(_)));
    }
}

#[test]
fn a_window_that_reaches_the_live_grid_shows_live_rows_below_the_frozen_ones() {
    let mut v = scrolled(4, 20, 30);
    let n = v.h.s.history_state().lines;
    let a = v.anchor_on_line(n - 2);
    v.capture_at(a, 6);
    let kinds = v.kinds();
    assert_eq!(&kinds[..2], [RowKind::Frozen, RowKind::Frozen]);
    assert!(kinds[2..].iter().all(|k| *k == RowKind::Live), "{kinds:?}");
    assert_eq!(
        v.frame.row(2).key().unwrap().line,
        v.first_line().saturating_add(n)
    );
}

/// Catches: the window size taken from the engine instead of the request in viewport mode.
#[test]
fn the_window_is_the_request_in_viewport_mode_and_the_engines_under_follow() {
    let mut v = scrolled(4, 20, 30);
    let a = v.anchor_on_line(3);
    v.capture_at(a, 9);
    assert_eq!(v.frame.size(), (9, 20));
    v.capture();
    assert_eq!(v.frame.size(), (4, 20));
    assert!(
        v.frame.last_report().full,
        "leaving the viewport is a full capture"
    );
    v.capture_at(a, 5);
    assert_eq!(v.frame.size(), (5, 20));
    assert!(v.frame.last_report().full);
}

#[test]
fn a_zero_window_and_an_oversized_window_are_refused_and_change_nothing() {
    let mut v = scrolled(4, 20, 30);
    let a = v.anchor_on_line(3);
    v.capture_at(a, 6);
    let before = (v.frame.generation(), v.all_text());
    let mut frame = std::mem::take(&mut v.frame);
    assert!(matches!(
        frame.begin(v.inputs(), ViewRequest::at(a, 0)),
        Err(CaptureError::ZeroWindow)
    ));
    let mut small = Frame::with_cell_cap(100);
    assert!(matches!(
        small.begin(v.inputs(), ViewRequest::at(a, 9)),
        Err(CaptureError::TooLarge { .. })
    ));
    v.frame = frame;
    assert_eq!((v.frame.generation(), v.all_text()), before);
}

#[test]
fn a_dropped_anchor_shows_the_newest_rows_like_follow() {
    let mut v = scrolled(4, 20, 30);
    let a = v.anchor_on_line(3);
    v.h.s.untrack(a);
    v.capture_at(a, 4);
    let at = v.all_text();
    v.capture();
    assert_eq!(at, v.all_text());
}

/// Catches: erased text reaching the frame after ED 3 (the snapshot in the plan is revoked).
#[test]
fn fill_revoked_draws_blank_not_erased_text() {
    let mut v = scrolled(4, 20, 60);
    let a = v.anchor_on_line(10);
    let mut frame = std::mem::take(&mut v.frame);
    let pending = frame
        .begin(v.inputs(), ViewRequest::at(a, 6))
        .expect("begin");
    // ED 3 between the lock hold and the fill: the plan's snapshot is revoked
    v.h.s.erase_scrollback();
    let report = pending.complete();
    v.frame = frame;
    assert!(report.needs_retry);
    assert_eq!(report.fill_failures, 0);
    assert!(
        v.kinds()
            .iter()
            .all(|k| *k == RowKind::Blank || *k == RowKind::Live),
        "{:?}",
        v.kinds()
    );
    assert!(
        !v.all_text().contains("row 1"),
        "no erased text: {}",
        v.all_text()
    );
    assert_eq!(
        v.frame.cache_bytes(),
        0,
        "the cache of a revoked read holds nothing"
    );
}

/// Catches: a revoked fill asking for no retry when the scrollbar numbers held no snapshot of
/// their own (they were settled), so nothing else would have asked for one.
#[test]
fn a_revoked_fill_asks_for_a_retry_even_when_the_numbers_are_settled() {
    let mut v = scrolled(4, 20, 60);
    let a = v.anchor_on_line(10);
    v.capture_at(a, 6);
    v.capture_at(a, 6);
    let reads = v.frame.numbers_reads();
    let mut frame = std::mem::take(&mut v.frame);
    // a capture that is begun and dropped leaves the frame incomplete: the next one refills
    drop(
        frame
            .begin(v.inputs(), ViewRequest::at(a, 6))
            .expect("begin"),
    );
    let pending = frame
        .begin(v.inputs(), ViewRequest::at(a, 6))
        .expect("begin");
    v.h.s.erase_scrollback();
    let report = pending.complete();
    v.frame = frame;
    assert!(report.full, "the refill is a full capture");
    assert_eq!(
        v.frame.numbers_reads(),
        reads,
        "the numbers read no history: only the fill saw the revocation"
    );
    assert!(report.needs_retry);
    assert!(!v.all_text().contains("row 1"), "{}", v.all_text());
}

#[test]
fn a_retry_after_revoked_takes_a_fresh_plan_and_converges() {
    let mut v = scrolled(4, 20, 60);
    v.lines(30, "new ");
    v.settle();
    let a = v.anchor_on_line(0);
    v.capture_at(a, 6);
    let report = v.capture_at(a, 6);
    assert!(!report.needs_retry);
}

/// Catches: a corrupt block drawn as empty text (the user would read a clean gap).
#[test]
fn corrupt_block_draws_a_marker_row_not_empty_text() {
    let mut v = scrolled(4, 20, 80);
    corrupt(&mut v, 1);
    let a = v.anchor_on_line(0);
    let report = v.capture_at(a, 24);
    assert!(report.corrupt_rows >= 1);
    assert_eq!(
        report.corrupt_rows as usize,
        v.kinds().iter().filter(|k| **k == RowKind::Corrupt).count()
    );
    for (r, k) in v.kinds().iter().enumerate() {
        if *k == RowKind::Corrupt {
            assert_eq!(v.frame.row(r).cells()[0].scalar(), Some('\u{FFFD}'));
            assert_eq!(v.frame.row(r).key(), None);
            assert_eq!(v.frame.row(r).id(), RowId::None);
        }
    }
    assert!(
        v.text(0).starts_with("row "),
        "the rows before the bad block are text"
    );
}

fn corrupt(v: &mut VRig, block: usize) {
    v.h.s.frozen_mut().debug_corrupt_block(block);
    v.h.lines(16, "z");
    v.h.s.settle(&v.h.t);
}

/// Catches: frozen cells resolved through the table snapshot (ids shift after growth or a sweep).
#[test]
fn frozen_rows_survive_table_growth_between_captures() {
    let mut v = VRig::new(4, 20);
    for i in 0..40 {
        let style = Style {
            fg: Color::Palette(i as u8),
            ..Style::default()
        };
        let id = v.h.t.intern_style(style);
        v.styled_line(&format!("s{i}"), id);
    }
    v.settle();
    // the view starts at line 10, so a row's local style id differs from its table id
    let a = v.anchor_on_line(10);
    v.capture_at(a, 12);
    let before: Vec<_> = (0..12).map(|r| styles_of(&v, r)).collect();
    for n in 100..160 {
        v.h.t.intern_style(Style {
            fg: Color::Rgb(n, 0, 0),
            ..Style::default()
        });
    }
    let report = v.capture_at(a, 12);
    assert!(report.table_snapshot_taken);
    let after: Vec<_> = (0..12).map(|r| styles_of(&v, r)).collect();
    assert_eq!(before, after);
    assert_eq!(before[3][0].fg, Color::Palette(13));
}

fn styles_of(v: &VRig, r: usize) -> Vec<Style> {
    v.frame
        .row(r)
        .cells()
        .iter()
        .map(|c| v.frame.style(r, c.style()))
        .collect()
}

/// Catches: a style flood costing text (overflow must degrade the style, never the characters).
#[test]
fn frozen_rows_degrade_styles_not_text_under_a_style_flood() {
    let mut v = VRig::new(4, 40);
    for i in 0..30u8 {
        let id = v.h.t.intern_style(Style {
            fg: Color::Palette(i),
            ..Style::default()
        });
        v.styled_line(&format!("flood {i}"), id);
    }
    v.settle();
    v.frame.debug_local_style_cap(8);
    let a = v.anchor_on_line(0);
    let report = v.capture_at(a, 20);
    assert_eq!(
        report.frozen_styles_degraded,
        20 - 8,
        "one style per line of the 20 shown, 8 fit"
    );
    for i in 0..20 {
        assert_eq!(v.text(i as usize), format!("flood {i}"), "text is intact");
    }
}

#[test]
fn viewport_rows_that_the_screen_did_not_change_are_kept_and_the_rest_copied() {
    let mut v = scrolled(4, 20, 30);
    let n = v.h.s.history_state().lines;
    let a = v.anchor_on_line(n - 1);
    v.capture_at(a, 5);
    let again = v.capture_at(a, 5);
    assert_eq!(
        again.rows_kept + again.rows_moved,
        4,
        "the four live rows are held"
    );
    assert_eq!(again.rows_copied, 0);
    v.h.s
        .grid_mut()
        .put_ascii(0, 0, b"X", D, tililix_engine::storage::CellAttrs::NONE);
    let after = v.capture_at(a, 5);
    assert_eq!(after.rows_copied, 1);
    assert!(
        v.frame
            .row_plan()
            .iter()
            .filter(|p| **p == RowPlan::Copy)
            .count()
            >= 1
    );
}

#[test]
fn a_clear_of_the_scrollback_empties_the_frames_cache_and_the_next_capture_is_full() {
    let mut v = scrolled(4, 20, 80);
    let a = v.anchor_on_line(0);
    v.capture_at(a, 12);
    assert!(
        v.frame.cache_bytes() > 0,
        "the fill decoded and kept a block"
    );
    v.h.s.erase_scrollback();
    let report = v.capture();
    assert_eq!(v.frame.cache_bytes(), 0);
    assert!(report.full);
}

#[test]
fn release_drops_the_plan_the_locals_and_the_cache() {
    let mut v = scrolled(4, 20, 80);
    let a = v.anchor_on_line(0);
    v.capture_at(a, 12);
    v.frame.release();
    assert_eq!(v.frame.cache_bytes(), 0);
    assert_eq!(v.frame.rows(), 0);
    assert!(v.capture_at(a, 12).full);
}

#[test]
fn the_cursor_shows_only_when_its_row_is_in_the_window() {
    let mut v = scrolled(4, 20, 30);
    v.cursor.row = 2;
    let n = v.h.s.history_state().lines;
    let a = v.anchor_on_line(n - 3);
    v.capture_at(a, 6);
    let cur = v
        .frame
        .cursor()
        .expect("the cursor's live row is in the window");
    assert_eq!(cur.row, 3 + 2);
    let far = v.anchor_on_line(0);
    v.capture_at(far, 3);
    assert!(v.frame.cursor().is_none());
}
fn sealed_view() -> (VRig, tililix_engine::storage::Anchor) {
    let mut v = scrolled(4, 20, 200);
    let a = v.anchor_on_line(5);
    v.capture_at(a, 6);
    (v, a)
}

/// Catches: planning (a snapshot, a decode, a row rebuild) on every capture of an idle scrolled view.
#[test]
fn an_unchanged_sealed_view_costs_no_decode_and_no_row_work() {
    let (mut v, a) = sealed_view();
    let decodes = v.frame.cache_decodes();
    let generation = v.frame.generation();
    let report = v.capture_at(a, 6);
    assert!(!report.changed && !report.full);
    assert_eq!(
        (
            report.rows_copied,
            report.rows_moved,
            report.frozen_rows_filled
        ),
        (0, 0, 0)
    );
    assert_eq!(report.rows_kept, 6);
    assert_eq!(v.frame.cache_decodes(), decodes);
    assert_eq!(v.frame.generation(), generation);
}

#[test]
fn output_below_a_sealed_view_does_not_refill_it_until_the_seal_moves() {
    let (mut v, a) = sealed_view();
    v.lines(3, "tail ");
    let report = v.capture_at(a, 6);
    assert_eq!(
        report.frozen_rows_filled, 0,
        "three lines do not seal a block of eight"
    );
    v.lines(40, "tail ");
    v.settle();
    assert!(
        v.capture_at(a, 6).frozen_rows_filled > 0,
        "the sealed end moved: refill"
    );
}

/// Catches: a key that ignores the width, the window, the anchor's place or a prune.
#[test]
fn each_part_of_the_key_defeats_the_skip() {
    let (mut v, _a) = sealed_view();
    let b = v.anchor_on_line(150);
    assert!(v.capture_at(b, 6).frozen_rows_filled > 0, "another top");
    assert!(v.capture_at(b, 5).frozen_rows_filled > 0, "another window");
    assert_eq!(
        v.capture_at(b, 5).frozen_rows_filled,
        0,
        "nothing moved: skipped"
    );
    v.h.s.set_history_budget(history_budget_lines(100));
    assert!(
        v.capture_at(b, 5).frozen_rows_filled > 0,
        "the first line moved"
    );
}

#[test]
fn a_width_change_refills() {
    let (mut v, a) = sealed_view();
    resize(&mut v, 4, 12);
    assert!(v.capture_at(a, 6).full);
}

/// Catches: the plan of a dropped scrolled `Pending` surviving into the next capture, which then
/// drew the old window over the live rows.
#[test]
fn a_dropped_scrolled_capture_leaves_no_plan_for_the_next_live_one() {
    let mut v = scrolled(4, 20, 60);
    let a = v.anchor_on_line(10);
    v.capture_at(a, 6);
    let b = v.anchor_on_line(20);
    let mut frame = std::mem::take(&mut v.frame);
    drop(
        frame
            .begin(v.inputs(), ViewRequest::at(b, 6))
            .expect("begin"),
    );
    v.frame = frame;
    v.capture();
    assert_eq!(v.frame.size(), (4, 20));
    let live = v.all_text();
    let mut fresh = VRig::new(4, 20);
    fresh.lines(60, "row ");
    fresh.settle();
    fresh.capture();
    assert_eq!(live, fresh.all_text());
    assert!(v.kinds().iter().all(|k| *k != RowKind::Frozen));
}

/// Catches: the same stale plan when the next capture is a scrolled one with another key.
#[test]
fn a_dropped_scrolled_capture_leaves_no_plan_for_the_next_scrolled_one() {
    let mut v = scrolled(4, 20, 60);
    let a = v.anchor_on_line(10);
    v.capture_at(a, 6);
    let b = v.anchor_on_line(20);
    let c = v.anchor_on_line(30);
    let mut frame = std::mem::take(&mut v.frame);
    drop(
        frame
            .begin(v.inputs(), ViewRequest::at(b, 6))
            .expect("begin"),
    );
    v.frame = frame;
    v.capture_at(c, 6);
    let text: Vec<_> = (0..6).map(|r| v.text(r)).collect();
    assert_eq!(
        text,
        ["row 30", "row 31", "row 32", "row 33", "row 34", "row 35"]
    );
}

/// Catches: a link flood pinning hundreds of MB in one frozen window (only the count was capped).
#[test]
fn frozen_rows_degrade_links_not_text_under_a_link_flood() {
    use tililix_engine::readers::view::LOCAL_LINK_BYTES_MAX;
    let (rows, cols) = (4_u16, 40_usize);
    let mut v = VRig::new(rows, cols as u16);
    let uri = format!("https://flood.test/{}", "x".repeat(2_000));
    let mut sizes = Vec::new();
    let lines = 60;
    for line in 0..lines {
        let styles: Vec<_> = (0..cols)
            .map(|c| {
                let id = format!("id{line}-{c}");
                sizes.push(uri.len() + id.len());
                v.link_style(Some(&id), &uri, false)
            })
            .collect();
        let runs: Vec<(&str, _)> = styles.iter().map(|s| ("x", *s)).collect();
        v.line_with(&runs);
    }
    v.lines(10, "tail ");
    v.settle();
    let a = v.anchor_on_line(0);
    let report = v.capture_at(a, lines as u16);
    let mut kept = 0;
    let mut bytes = 0;
    for size in &sizes {
        if bytes + size > LOCAL_LINK_BYTES_MAX {
            break;
        }
        bytes += size;
        kept += 1;
    }
    let linked: usize = (0..lines)
        .map(|r| {
            (0..cols)
                .filter(|&c| v.frame.link_at(r, c).is_some())
                .count()
        })
        .sum();
    assert_eq!(linked, kept, "the links up to the byte cap, no more");
    assert_eq!(
        usize::try_from(report.frozen_links_degraded).unwrap(),
        lines * cols - kept
    );
    for r in 0..lines {
        assert_eq!(v.text(r), "x".repeat(cols), "the text is intact");
    }
    assert!(
        v.frame.memory_bytes() < 2 * LOCAL_LINK_BYTES_MAX + (1 << 20),
        "each link is held once: {}",
        v.frame.memory_bytes()
    );
}

/// Catches: a read error that a retry would repeat asking for retries forever, or a failure
/// that is not counted, or one that leaves the frame trusting its rows.
#[test]
fn a_read_error_a_retry_would_repeat_is_counted_and_asks_for_no_retry() {
    use tililix_engine::storage::ReadError;
    for error in [
        ReadError::BudgetTooLarge,
        ReadError::LineTooLong,
        ReadError::BadResume,
    ] {
        let mut v = scrolled(4, 20, 60);
        let a = v.anchor_on_line(10);
        v.frame.debug_fail_next_fill(error);
        let report = v.capture_at(a, 6);
        assert_eq!(report.fill_failures, 1, "{error:?}");
        assert!(!report.needs_retry, "{error:?}");
        assert_eq!(v.frame.size(), (6, 20), "the window stays whole");
        let again = v.capture_at(a, 6);
        assert_eq!(
            again.fill_failures, 0,
            "the next capture refills: {error:?}"
        );
        assert_eq!(v.text(0), "row 10");
    }
}

/// Catches: a not-ready or not-sealed read counted as a failure instead of a retry.
#[test]
fn a_read_that_is_not_ready_or_not_sealed_asks_for_a_retry_and_is_no_failure() {
    use tililix_engine::storage::{LineId, ReadError};
    let (first_line, end_line) = (LineId::ORIGIN, LineId::ORIGIN.saturating_add(1));
    for error in [
        ReadError::NotReady,
        ReadError::NotSealed {
            first_line,
            end_line,
        },
    ] {
        let mut v = scrolled(4, 20, 60);
        let a = v.anchor_on_line(10);
        v.frame.debug_fail_next_fill(error);
        let report = v.capture_at(a, 6);
        assert!(report.needs_retry, "{error:?}");
        assert_eq!(report.fill_failures, 0, "{error:?}");
        let again = v.capture_at(a, 6);
        assert!(!again.needs_retry && again.fill_failures == 0, "{error:?}");
        assert_eq!(v.text(0), "row 10");
    }
}
