//! Copy of a selection spanning the whole scrollback; runs alone through scripts/gtk-test.sh.

use super::link_tests::cell_point;
use super::visibility_tests::{focused_pane, seeded_app, terminal};
use super::*;

const NONE: gdk4::ModifierType = gdk4::ModifierType::empty();
/// The modifier state of a motion with the primary button held.
const HELD: gdk4::ModifierType = gdk4::ModifierType::BUTTON1_MASK;

#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh copying_a_selection_of_a_hundred_thousand_rows_delivers_all_of_it"]
fn copying_a_selection_of_a_hundred_thousand_rows_delivers_all_of_it() {
    let (app, _wid, tid) = seeded_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    let lines: Vec<String> = (0..100_000).map(|i| format!("row {i:06}")).collect();
    for chunk in lines.chunks(5_000) {
        term.process_output(format!("{}\r\n", chunk.join("\r\n")).as_bytes());
    }
    // The drag of `a_drag_from_history_to_the_screen_copies_every_row`, from the top of the
    // history down past the grid; the far overshoot makes each auto-scroll step about a
    // thousand rows, so the whole history scrolls by in seconds.
    term.imp().scroll_for_test(-1_000_000);
    let (x, y) = cell_point(&term, 0, 0);
    term.imp().on_press(gdk4::BUTTON_PRIMARY, 1, x, y, NONE);
    let (_, bottom) = term
        .imp()
        .hit_geometry()
        .expect("geometry")
        .grid_span_logical();
    let below = bottom + 20_000.0;
    term.imp().on_motion(x, below, HELD);
    let at_bottom = || {
        let (total, offset, len) = term.imp().viewport_for_test();
        offset + len >= total
    };
    assert!(
        pump_until(Duration::from_secs(60), at_bottom),
        "auto-scroll stalled"
    );
    term.imp().on_release(gdk4::BUTTON_PRIMARY, x, below, NONE);
    let text = term.imp().selection_text().expect("a selection");
    let got: Vec<&str> = text
        .trim_end()
        .lines()
        .filter(|l| l.starts_with("row "))
        .collect();
    assert_eq!(got.len(), lines.len(), "every row is copied once");
    assert_eq!(got.first().copied(), Some("row 000000"));
    assert_eq!(got.last().copied(), Some("row 099999"));
}
