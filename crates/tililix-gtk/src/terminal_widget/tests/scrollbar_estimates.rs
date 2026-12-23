//! The scrollbar works on estimated row counts while the width scan runs: the thumb moves and
//! the text it lands on never changes when the counts finish. Each test runs alone through
//! `scripts/gtk-test.sh <name>`.

use super::*;
use tililix_engine::storage::batch::{MaintainBudget, WorkRemaining};

/// A pane fed wide-text lines that need their cells walked to count, no idle step run.
fn flooded() -> TerminalWidget {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let lines: String = (0..3000)
        .map(|i| format!("{i} \u{4e2d}\u{6587} {}\r\n", "w".repeat(150)))
        .collect();
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.feed(lines.as_bytes()));
    widget.imp().refresh_snapshot_blocking();
    widget
}

/// The first visible row's text, and the anchor it hangs from.
fn first_row(widget: &TerminalWidget) -> (String, Option<tililix_engine::storage::Pos>) {
    widget.imp().refresh_snapshot_blocking();
    let snap = widget.imp().snapshot();
    let frame = snap.frame();
    let text: String = frame
        .row(0)
        .cells()
        .iter()
        .filter_map(|c| c.scalar())
        .collect();
    (text.trim_end().to_owned(), frame.viewport().top)
}

fn drag_to(widget: &TerminalWidget, fraction: f64) {
    widget.imp().sync_adjustment_from_terminal();
    let adj = &widget.imp().scroll_adjustment;
    widget.imp().is_user_dragging.set(true);
    adj.set_value(adj.upper() * fraction);
    widget.imp().is_user_dragging.set(false);
}

fn finish_counts(widget: &TerminalWidget) {
    for _ in 0..100_000 {
        let work = widget
            .imp()
            .with_terminal(LockSite::Other, |t| t.maintain(MaintainBudget::IDLE))
            .unwrap_or_default();
        if !work.contains(WorkRemaining::WIDTHS) {
            return;
        }
    }
    panic!("the scan did not finish");
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh the_wheel_scrolls_at_once_on_a_fresh_flood"]
fn the_wheel_scrolls_at_once_on_a_fresh_flood() {
    let widget = flooded();
    assert!(!widget.imp().snapshot().frame().viewport().exact);
    let (_, before, _) = widget.imp().viewport_for_test();
    widget
        .imp()
        .on_wheel(-1.0, (20.0, 100.0), gdk4::ModifierType::empty());
    let (_, after, _) = widget.imp().viewport_for_test();
    assert!(
        after < before,
        "the wheel moved the view: {before} -> {after}"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh the_scrollbar_thumb_moves_while_counts_are_inexact"]
fn the_scrollbar_thumb_moves_while_counts_are_inexact() {
    let widget = flooded();
    assert!(!widget.imp().snapshot().frame().viewport().exact);
    let (_, bottom, _) = widget.imp().viewport_for_test();
    let (_, top0) = first_row(&widget);
    drag_to(&widget, 0.5);
    let (_, offset, _) = widget.imp().viewport_for_test();
    let (_, top1) = first_row(&widget);
    assert!(offset < bottom, "the offset moved: {bottom} -> {offset}");
    assert_ne!(top0, top1);
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh the_text_does_not_jump_when_counts_finish"]
fn the_text_does_not_jump_when_counts_finish() {
    let widget = flooded();
    drag_to(&widget, 0.4);
    let landed = first_row(&widget);
    let moves = widget.imp().viewport_moves_for_test();
    finish_counts(&widget);
    widget.imp().sync_adjustment_from_terminal();
    assert_eq!(first_row(&widget), landed, "same row text and same anchor");
    assert!(widget.imp().snapshot().frame().viewport().exact);
    assert_eq!(
        widget.imp().viewport_moves_for_test(),
        moves,
        "a correction of the numbers moves nothing"
    );
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_thumb_correction_is_not_a_user_scroll"]
fn a_thumb_correction_is_not_a_user_scroll() {
    let widget = flooded();
    drag_to(&widget, 0.4);
    first_row(&widget);
    let epoch = widget.imp().search.user_scroll_epoch.get();
    let moves = widget.imp().viewport_moves_for_test();
    finish_counts(&widget);
    first_row(&widget);
    widget.imp().sync_adjustment_from_terminal();
    assert_eq!(widget.imp().search.user_scroll_epoch.get(), epoch);
    assert_eq!(widget.imp().viewport_moves_for_test(), moves);
}

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh an_estimated_drag_marks_the_cell_age_delta_unknown"]
fn an_estimated_drag_marks_the_cell_age_delta_unknown() {
    let widget = flooded();
    let moves = widget.imp().viewport_moves_for_test();
    drag_to(&widget, 0.3);
    widget.imp().refresh_snapshot_blocking();
    let generation = widget.imp().snapshot().generation();
    let inputs = widget.imp().frame_age_inputs(0, generation);
    assert!(inputs.viewport_moves > moves, "the drag counts as a move");
    assert_eq!(
        inputs.scroll_delta, None,
        "its distance is only an estimate"
    );
}

/// A pane whose every wide-text line carries a link at the same cells.
fn flooded_with_links() -> TerminalWidget {
    crate::test_display::init_test_display();
    let widget = quiet_widget();
    let lines: String = (0..3000)
        .map(|i| {
            format!(
                "{i:04} \u{4e2d}\u{6587} https://example.test/p{i} {}\r\n",
                "w".repeat(150)
            )
        })
        .collect();
    widget
        .imp()
        .with_terminal(LockSite::Other, |t| t.feed(lines.as_bytes()));
    widget.imp().refresh_snapshot_blocking();
    widget
}

/// Catches: a hover or selection cache keyed on the row offset. The counts finish under a still
/// view: the offset and total change, the text does not, so the hovered link stays fresh (the
/// motion over it looks nothing up) and the selection copies the same text.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_hover_and_a_selection_survive_the_counts_finishing_under_a_still_view"]
fn a_hover_and_a_selection_survive_the_counts_finishing_under_a_still_view() {
    use super::link_tests::cell_point;
    let widget = flooded_with_links();
    drag_to(&widget, 0.4);
    first_row(&widget);
    let (link_row, link_col) = {
        let snap = widget.imp().snapshot();
        let frame = snap.frame();
        (0..frame.rows())
            .find_map(|r| {
                let cells = frame.row(r).cells();
                let h = cells.iter().position(|c| c.scalar() == Some('h'))?;
                Some((r, h + 2))
            })
            .expect("a row showing a link start")
    };
    let (x, y) = cell_point(&widget, link_row, link_col);
    widget.imp().update_hovered_url(x, y);
    let url = widget
        .imp()
        .hovered_link_for_test()
        .map(|(url, ..)| url)
        .expect("a link under the pointer");
    assert!(url.starts_with("https://example.test/p"), "{url}");
    // A cell with no link: only the probe cache can skip its lookup.
    let (px, py) = cell_point(&widget, link_row, 0);
    widget.imp().update_hovered_url(px, py);
    assert_eq!(widget.imp().hovered_link_for_test(), None);
    let probe = widget.imp().sel.last_probe.get();
    assert!(probe.is_some());
    let before = widget.imp().snapshot().frame().viewport();
    assert!(!before.exact);

    widget
        .imp()
        .set_selection((0, 0), (link_row.max(1), link_col));
    let copied = widget.imp().selection_text().expect("a selection");
    assert!(copied.contains("\u{4e2d}\u{6587}"), "{copied}");

    finish_counts(&widget);
    first_row(&widget);
    let after = widget.imp().snapshot().frame().viewport();
    assert!(after.exact, "the counts finished");
    assert_eq!(after.top, before.top, "the view did not move");
    assert_ne!(
        (after.total, after.offset),
        (before.total, before.offset),
        "the numbers were corrected"
    );

    widget.imp().update_hovered_url(px, py);
    assert_eq!(
        widget.imp().sel.last_probe.get(),
        probe,
        "the same cell of the same frame and view: no lookup was made"
    );
    widget.imp().update_hovered_url(x, y);
    assert_eq!(
        widget.imp().hovered_link_for_test().map(|(url, ..)| url),
        Some(url),
        "the link is still found"
    );
    assert_eq!(
        widget.imp().selection_text().as_deref(),
        Some(copied.as_str()),
        "the same text is selected"
    );
}
