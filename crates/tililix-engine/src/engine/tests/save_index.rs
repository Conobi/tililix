//! DECSC/DECRC and index steps. Key mutations: DECRC restoring a stale pending wrap; DECRC with
//! nothing saved leaving origin on; RI clearing pending wrap on a scrolling step; IND at the
//! bottom moving the cursor.

use crate::engine::cursor::{self, IndexKind, IndexStep};
use crate::engine::modes::Mode;
use crate::engine::state::{Term, TermConfig};
use crate::parser::{CharsetId, CharsetOp, GSlot};
use crate::storage::{Color, Size};

fn term() -> Term {
    Term::new(&TermConfig::new(Size { rows: 10, cols: 20 }))
}

fn pos(t: &Term) -> (u16, u16, bool) {
    let c = t.screen_state().cursor;
    (c.row, c.col, c.pending_wrap)
}

#[test]
fn save_then_restore_returns_cursor_pen_origin_and_charsets() {
    let mut t = term();
    cursor::set(&mut t, 4, 7);
    t.screen_state_mut()
        .pen
        .style
        .set(|s| s.fg = Color::Palette(3));
    t.screen_state_mut().pen.protected = true;
    t.modes.set(Mode::Origin, true);
    t.screen_state_mut().charsets.apply(CharsetOp::Designate {
        slot: GSlot::G0,
        set: CharsetId::DecSpecial,
    });
    cursor::save(&mut t);
    cursor::set(&mut t, 0, 0);
    t.screen_state_mut()
        .pen
        .style
        .set(|s| s.fg = Color::Default);
    t.screen_state_mut().pen.protected = false;
    t.modes.set(Mode::Origin, false);
    t.screen_state_mut().charsets = Default::default();
    cursor::restore(&mut t);
    assert_eq!(pos(&t), (4, 7, false));
    assert_eq!(t.screen_state().pen.style.style().fg, Color::Palette(3));
    assert!(t.screen_state().pen.protected && t.modes.get(Mode::Origin));
    assert_eq!(
        t.screen_state_mut().charsets.resolve_for_print(),
        CharsetId::DecSpecial
    );
}

#[test]
fn restore_keeps_pending_wrap_only_when_still_on_the_limit() {
    let mut t = term();
    cursor::set(&mut t, 2, 19);
    t.screen_state_mut().cursor.pending_wrap = true;
    cursor::save(&mut t);
    cursor::restore(&mut t);
    assert_eq!(pos(&t), (2, 19, true));
    t.modes.set(Mode::LeftRightMargins, true);
    t.region.left = 0;
    t.region.right = 9;
    cursor::restore(&mut t);
    assert_eq!(
        pos(&t),
        (2, 19, true),
        "col 19 is right of margin 9: limit is the last column"
    );
    cursor::set(&mut t, 2, 5);
    t.screen_state_mut().cursor.pending_wrap = true;
    cursor::save(&mut t);
    t.region.right = 8;
    cursor::restore(&mut t);
    assert!(!pos(&t).2, "mutation: stale pending wrap restored");
}

#[test]
fn restore_with_nothing_saved_homes_and_resets_the_pen() {
    let mut t = term();
    cursor::set(&mut t, 4, 4);
    t.screen_state_mut()
        .pen
        .style
        .set(|s| s.fg = Color::Palette(1));
    t.screen_state_mut().pen.protected = true;
    t.modes.set(Mode::Origin, true);
    cursor::restore(&mut t);
    assert_eq!(pos(&t), (0, 0, false));
    assert_eq!(t.screen_state().pen.style.style().fg, Color::Default);
    assert!(!t.screen_state().pen.protected);
    assert!(!t.modes.get(Mode::Origin), "mutation: origin kept");
}

#[test]
fn each_screen_has_its_own_saved_cursor() {
    use crate::storage::ScreenKey;
    let mut t = term();
    cursor::set(&mut t, 3, 3);
    cursor::save(&mut t);
    t.active = ScreenKey::Alternate;
    cursor::restore(&mut t);
    assert_eq!(pos(&t), (0, 0, false), "the alternate screen saved nothing");
}

#[test]
fn index_moves_down_and_scrolls_only_at_the_bottom_inside_the_margins() {
    let mut t = term();
    cursor::set(&mut t, 3, 4);
    assert_eq!(
        cursor::take_step(&mut t, IndexKind::Index),
        IndexStep::Moved
    );
    assert_eq!(pos(&t), (4, 4, false));
    t.region.bottom = 6;
    cursor::set(&mut t, 6, 4);
    assert_eq!(
        cursor::take_step(&mut t, IndexKind::Index),
        IndexStep::ScrollUp
    );
    assert_eq!(pos(&t), (6, 4, false), "mutation: cursor moved");
    cursor::set(&mut t, 9, 4);
    assert_eq!(cursor::take_step(&mut t, IndexKind::Index), IndexStep::Stay);
    cursor::set(&mut t, 7, 4);
    assert_eq!(
        cursor::take_step(&mut t, IndexKind::Index),
        IndexStep::Moved,
        "below the region"
    );
    t.modes.set(Mode::LeftRightMargins, true);
    t.region.left = 5;
    t.region.right = 9;
    cursor::set(&mut t, 6, 2);
    assert_eq!(
        cursor::take_step(&mut t, IndexKind::Index),
        IndexStep::Stay,
        "bottom, outside the columns"
    );
}

#[test]
fn index_clears_pending_wrap_and_reverse_index_keeps_it_on_a_scroll() {
    let mut t = term();
    cursor::set(&mut t, 3, 19);
    t.screen_state_mut().cursor.pending_wrap = true;
    cursor::take_step(&mut t, IndexKind::Index);
    assert!(!pos(&t).2);
    cursor::set(&mut t, 0, 19);
    t.screen_state_mut().cursor.pending_wrap = true;
    assert_eq!(
        cursor::take_step(&mut t, IndexKind::Reverse),
        IndexStep::ScrollDown
    );
    assert!(pos(&t).2, "mutation: cleared on scroll");
    cursor::set(&mut t, 5, 19);
    t.screen_state_mut().cursor.pending_wrap = true;
    assert_eq!(
        cursor::take_step(&mut t, IndexKind::Reverse),
        IndexStep::Moved
    );
    assert_eq!(pos(&t), (4, 19, false));
}

#[test]
fn back_and_forward_index_move_or_shift_columns_at_the_margins() {
    let mut t = term();
    t.modes.set(Mode::LeftRightMargins, true);
    t.region.left = 5;
    t.region.right = 9;
    cursor::set(&mut t, 2, 5);
    assert_eq!(
        cursor::take_step(&mut t, IndexKind::BackIndex),
        IndexStep::InsertColumn
    );
    cursor::set(&mut t, 2, 7);
    assert_eq!(
        cursor::take_step(&mut t, IndexKind::BackIndex),
        IndexStep::Moved
    );
    assert_eq!(pos(&t).1, 6);
    cursor::set(&mut t, 2, 9);
    assert_eq!(
        cursor::take_step(&mut t, IndexKind::ForwardIndex),
        IndexStep::DeleteColumn
    );
    cursor::set(&mut t, 2, 7);
    assert_eq!(
        cursor::take_step(&mut t, IndexKind::ForwardIndex),
        IndexStep::Moved
    );
    t.modes.set(Mode::LeftRightMargins, false);
    t.region.left = 0;
    t.region.right = 19;
    cursor::set(&mut t, 2, 0);
    assert_eq!(
        cursor::take_step(&mut t, IndexKind::BackIndex),
        IndexStep::InsertColumn
    );
    cursor::set(&mut t, 2, 19);
    assert_eq!(
        cursor::take_step(&mut t, IndexKind::ForwardIndex),
        IndexStep::DeleteColumn
    );
}
