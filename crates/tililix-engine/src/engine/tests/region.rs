//! Margins. Key mutations: accepting top == bottom; homing on an invalid DECSLRM; DECSLRM accepted
//! without mode 69; mode-69 reset leaving a stale pending wrap.

use crate::engine::cursor;
use crate::engine::modes::Mode;
use crate::engine::region::{apply_margins, on_mode69_reset};
use crate::engine::state::{Term, TermConfig};
use crate::parser::MarginOp;
use crate::storage::Size;

fn term() -> Term {
    Term::new(&TermConfig::new(Size { rows: 10, cols: 20 }))
}

fn tb(top: Option<u16>, bottom: Option<u16>) -> MarginOp {
    MarginOp::TopBottom { top, bottom }
}

fn lr(left: Option<u16>, right: Option<u16>) -> MarginOp {
    MarginOp::LeftRight { left, right }
}

#[test]
fn decstbm_sets_the_band_and_homes() {
    let mut t = term();
    cursor::set(&mut t, 5, 5);
    assert!(apply_margins(&mut t, tb(Some(3), Some(7))));
    assert_eq!((t.region.top, t.region.bottom), (2, 6));
    assert_eq!(
        (t.screen_state().cursor.row, t.screen_state().cursor.col),
        (0, 0)
    );
}

#[test]
fn decstbm_defaults_and_clamps() {
    let mut t = term();
    apply_margins(&mut t, tb(None, None));
    assert_eq!((t.region.top, t.region.bottom), (0, 9));
    apply_margins(&mut t, tb(Some(0), Some(99)));
    assert_eq!(
        (t.region.top, t.region.bottom),
        (0, 9),
        "0 counts as 1, bottom clamps"
    );
    apply_margins(&mut t, tb(Some(4), None));
    assert_eq!((t.region.top, t.region.bottom), (3, 9));
}

#[test]
fn decstbm_with_top_not_above_bottom_is_ignored_and_does_not_home() {
    let mut t = term();
    apply_margins(&mut t, tb(Some(3), Some(7)));
    cursor::set(&mut t, 4, 4);
    apply_margins(&mut t, tb(Some(5), Some(5)));
    apply_margins(&mut t, tb(Some(8), Some(2)));
    assert_eq!(
        (t.region.top, t.region.bottom),
        (2, 6),
        "mutation: top == bottom accepted"
    );
    assert_eq!(t.screen_state().cursor.row, 4);
}

#[test]
fn decstbm_homes_to_the_region_in_origin_mode() {
    let mut t = term();
    t.modes.set(Mode::Origin, true);
    apply_margins(&mut t, tb(Some(3), Some(7)));
    assert_eq!(t.screen_state().cursor.row, 2);
}

#[test]
fn decslrm_needs_mode_69() {
    let mut t = term();
    apply_margins(&mut t, lr(Some(3), Some(8)));
    assert_eq!(
        (t.region.left, t.region.right),
        (0, 19),
        "mutation: accepted without 69"
    );
    t.modes.set(Mode::LeftRightMargins, true);
    cursor::set(&mut t, 4, 4);
    apply_margins(&mut t, lr(Some(3), Some(8)));
    assert_eq!((t.region.left, t.region.right), (2, 7));
    assert_eq!(
        (t.screen_state().cursor.row, t.screen_state().cursor.col),
        (0, 0)
    );
    cursor::set(&mut t, 4, 4);
    apply_margins(&mut t, lr(Some(6), Some(6)));
    assert_eq!((t.region.left, t.region.right), (2, 7));
    assert_eq!(
        t.screen_state().cursor.row,
        4,
        "mutation: invalid DECSLRM homed"
    );
}

#[test]
fn bare_csi_s_means_save_cursor_unless_mode_69_is_set() {
    let mut t = term();
    assert!(
        !apply_margins(&mut t, MarginOp::LeftRightOrSaveCursor),
        "caller saves the cursor"
    );
    t.modes.set(Mode::LeftRightMargins, true);
    assert!(apply_margins(&mut t, MarginOp::LeftRightOrSaveCursor));
    assert_eq!((t.region.left, t.region.right), (0, 19));
}

#[test]
fn resetting_mode_69_restores_full_width_and_revalidates_pending_wrap() {
    let mut t = term();
    t.modes.set(Mode::LeftRightMargins, true);
    apply_margins(&mut t, lr(Some(3), Some(8)));
    cursor::set(&mut t, 2, 7);
    t.screen_state_mut().cursor.pending_wrap = true;
    t.modes.set(Mode::LeftRightMargins, false);
    on_mode69_reset(&mut t);
    assert_eq!((t.region.left, t.region.right), (0, 19));
    assert!(
        !t.screen_state().cursor.pending_wrap,
        "mutation: stale pending wrap"
    );
}

#[test]
fn widening_the_margins_clears_a_stale_pending_wrap_on_the_inactive_screen() {
    use crate::storage::ScreenKey;
    let mut t = term();
    t.modes.set(Mode::LeftRightMargins, true);
    apply_margins(&mut t, lr(Some(1), Some(10)));
    // The primary screen sits on the old right margin with a wrap pending, then the alternate is active.
    cursor::set(&mut t, 2, 9);
    t.primary.cursor.pending_wrap = true;
    t.active = ScreenKey::Alternate;
    apply_margins(&mut t, lr(Some(1), Some(20)));
    assert!(
        !t.primary.cursor.pending_wrap,
        "mutation: only the active screen is revalidated"
    );
}
