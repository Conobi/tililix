//! Cursor motion. Key mutations: CUU stopping at row 0 inside the region; CUB ignoring the left
//! margin; pending wrap surviving a move; reverse wrap not consuming the pending flag.

use crate::engine::cursor::{self, cub, cud, cuf, cuu, RowWraps};
use crate::engine::modes::Mode;
use crate::engine::state::{Term, TermConfig};
use crate::parser::CursorOp;
use crate::storage::Size;

struct Wraps(Vec<bool>);
impl RowWraps for Wraps {
    fn wraps(&self, row: u16) -> bool {
        self.0.get(usize::from(row)).copied().unwrap_or(false)
    }
}

fn term(rows: u16, cols: u16) -> Term {
    Term::new(&TermConfig::new(Size { rows, cols }))
}

fn at(t: &mut Term, row: u16, col: u16) {
    cursor::set(t, row, col);
}

fn pos(t: &Term) -> (u16, u16, bool) {
    let c = t.screen_state().cursor;
    (c.row, c.col, c.pending_wrap)
}

#[test]
fn kernels_stop_at_the_region_edge_they_are_inside_and_at_the_grid_edge_outside() {
    // rows 2..=5 of a 10-row grid
    assert_eq!(cuu(4, 2, 3), 2, "inside: stops at top");
    assert_eq!(
        cuu(1, 2, 3),
        0,
        "above the region: stops at 0, mutation: top"
    );
    assert_eq!(cud(4, 5, 99, 10), 5);
    assert_eq!(cud(7, 5, 99, 10), 9, "below the region: last row");
    assert_eq!(cuf(3, 8, 5, 80), 8);
    assert_eq!(cuf(9, 8, 5, 80), 14);
    assert_eq!(cuf(9, 8, 200, 80), 79);
    assert_eq!(
        cub(10, 5, 99, 80),
        5,
        "right of the left margin: stops at it"
    );
    assert_eq!(
        cub(3, 5, 99, 80),
        0,
        "left of the margin: stops at 0, mutation"
    );
}

#[test]
fn set_clamps_and_clears_pending_wrap() {
    let mut t = term(5, 10);
    t.screen_state_mut().cursor.pending_wrap = true;
    at(&mut t, 99, 99);
    assert_eq!(pos(&t), (4, 9, false));
}

#[test]
fn cup_is_one_based_clamped_and_origin_relative() {
    let mut t = term(10, 20);
    let w = Wraps(vec![]);
    cursor::apply_move(&mut t, &w, CursorOp::Position { row: 3, col: 4 });
    assert_eq!(pos(&t), (2, 3, false));
    cursor::apply_move(&mut t, &w, CursorOp::Position { row: 99, col: 99 });
    assert_eq!(pos(&t), (9, 19, false));
    t.region.top = 2;
    t.region.bottom = 6;
    t.modes.set(Mode::Origin, true);
    cursor::apply_move(&mut t, &w, CursorOp::Position { row: 1, col: 1 });
    assert_eq!(pos(&t), (2, 0, false));
    cursor::apply_move(&mut t, &w, CursorOp::Position { row: 99, col: 1 });
    assert_eq!(pos(&t), (6, 0, false), "clamped into the region");
}

#[test]
fn cha_vpa_hpr_vpr_go_through_the_same_clamp() {
    let mut t = term(10, 20);
    let w = Wraps(vec![]);
    at(&mut t, 3, 3);
    cursor::apply_move(&mut t, &w, CursorOp::Column(99));
    assert_eq!(pos(&t), (3, 19, false));
    cursor::apply_move(&mut t, &w, CursorOp::Row(2));
    assert_eq!(pos(&t), (1, 19, false));
    cursor::apply_move(&mut t, &w, CursorOp::RowRel(3));
    assert_eq!(pos(&t), (4, 19, false));
    cursor::apply_move(&mut t, &w, CursorOp::ColumnRel(u16::MAX));
    assert_eq!(pos(&t), (4, 19, false));
}

#[test]
fn every_move_clears_pending_wrap_and_next_prev_line_go_to_the_margin() {
    for op in [
        CursorOp::Up(1),
        CursorOp::Down(1),
        CursorOp::Forward(1),
        CursorOp::Back(1),
        CursorOp::NextLine(1),
        CursorOp::PrevLine(1),
        CursorOp::Column(1),
        CursorOp::Row(1),
        CursorOp::Position { row: 1, col: 1 },
    ] {
        let mut t = term(5, 10);
        at(&mut t, 2, 9);
        t.screen_state_mut().cursor.pending_wrap = true;
        cursor::apply_move(&mut t, &Wraps(vec![]), op);
        assert!(!pos(&t).2, "{op:?} left pending wrap set");
    }
    let mut t = term(5, 10);
    t.modes.set(Mode::LeftRightMargins, true);
    t.region.left = 3;
    t.region.right = 8;
    at(&mut t, 2, 6);
    cursor::apply_move(&mut t, &Wraps(vec![]), CursorOp::NextLine(2));
    assert_eq!(pos(&t), (4, 3, false));
    cursor::apply_move(&mut t, &Wraps(vec![]), CursorOp::PrevLine(1));
    assert_eq!(pos(&t), (3, 3, false));
}

#[test]
fn carriage_return_goes_to_the_left_margin_only_from_inside_or_in_origin_mode() {
    let mut t = term(5, 20);
    t.modes.set(Mode::LeftRightMargins, true);
    t.region.left = 5;
    t.region.right = 15;
    at(&mut t, 1, 8);
    cursor::carriage_return(&mut t);
    assert_eq!(pos(&t).1, 5);
    at(&mut t, 1, 2);
    cursor::carriage_return(&mut t);
    assert_eq!(pos(&t).1, 0, "left of the margin: column 0");
    t.modes.set(Mode::Origin, true);
    at(&mut t, 1, 2);
    cursor::carriage_return(&mut t);
    assert_eq!(pos(&t).1, 5);
}

#[test]
fn backspace_without_reverse_wrap_stops_at_the_left_limit() {
    let mut t = term(5, 10);
    at(&mut t, 2, 0);
    cursor::apply_move(&mut t, &Wraps(vec![true; 5]), CursorOp::Back(3));
    assert_eq!(pos(&t), (2, 0, false), "mode 45 is off");
}

#[test]
fn reverse_wrap_mode_45_needs_the_previous_row_to_have_wrapped() {
    let mut t = term(5, 10);
    t.modes.set(Mode::ReverseWrap, true);
    at(&mut t, 2, 1);
    cursor::apply_move(
        &mut t,
        &Wraps(vec![false, true, false, false, false]),
        CursorOp::Back(3),
    );
    assert_eq!(pos(&t), (1, 8, false));
    at(&mut t, 2, 1);
    cursor::apply_move(&mut t, &Wraps(vec![false; 5]), CursorOp::Back(3));
    assert_eq!(pos(&t), (2, 0, false), "no wrap flag: stops");
    at(&mut t, 0, 1);
    cursor::apply_move(&mut t, &Wraps(vec![true; 5]), CursorOp::Back(5));
    assert_eq!(pos(&t), (0, 0, false), "row 0 stops");
}

#[test]
fn reverse_wrap_consumes_one_count_for_a_pending_wrap() {
    let mut t = term(5, 10);
    t.modes.set(Mode::ReverseWrap, true);
    at(&mut t, 2, 9);
    t.screen_state_mut().cursor.pending_wrap = true;
    cursor::apply_move(&mut t, &Wraps(vec![true; 5]), CursorOp::Back(2));
    assert_eq!(pos(&t), (2, 8, false), "mutation: pending not consumed");
}

#[test]
fn extended_reverse_wrap_1045_wraps_from_the_top_left_to_the_bottom_right() {
    let mut t = term(5, 10);
    t.modes.set(Mode::ReverseWrapExtended, true);
    at(&mut t, 0, 0);
    cursor::apply_move(&mut t, &Wraps(vec![false; 5]), CursorOp::Back(1));
    assert_eq!(pos(&t), (4, 9, false));
}

#[test]
fn a_reverse_wrap_flood_is_reduced_modulo_the_band_and_returns_fast() {
    let mut t = term(24, 80);
    t.modes.set(Mode::ReverseWrapExtended, true);
    at(&mut t, 5, 7);
    let w = Wraps(vec![true; 24]);
    cursor::apply_move(&mut t, &w, CursorOp::Back(u16::MAX));
    let flood = pos(&t);
    // 65535 mod 1920 = 255 steps back from linear index 5 * 80 + 7 = 407
    assert_eq!(flood, (1, 152 - 80, false));
    let mut u = term(24, 80);
    u.modes.set(Mode::ReverseWrapExtended, true);
    at(&mut u, 5, 7);
    for _ in 0..255 {
        cursor::apply_move(&mut u, &w, CursorOp::Back(1));
    }
    assert_eq!(
        pos(&u),
        flood,
        "the reduced count equals stepping one at a time"
    );
}

fn margins(t: &mut Term, top: u16, bottom: u16, left: u16, right: u16) {
    t.modes.set(Mode::LeftRightMargins, true);
    t.region.top = top;
    t.region.bottom = bottom;
    t.region.left = left;
    t.region.right = right;
}

#[test]
fn reverse_wrap_walks_from_outside_the_margins_as_libghostty_does() {
    // Mode 45, cursor above the top margin on the left margin: libghostty jumps to (top, left).
    let mut t = term(10, 20);
    t.modes.set(Mode::ReverseWrap, true);
    margins(&mut t, 4, 8, 0, 19);
    at(&mut t, 2, 0);
    cursor::apply_move(&mut t, &Wraps(vec![true; 10]), CursorOp::Back(1));
    assert_eq!(pos(&t), (4, 0, false), "mutation: stays above the margin");
    // Above the margin, the previous row wrapped: the walk goes on up to the right margin.
    let mut t = term(10, 20);
    t.modes.set(Mode::ReverseWrap, true);
    margins(&mut t, 4, 8, 2, 15);
    at(&mut t, 3, 1);
    cursor::apply_move(&mut t, &Wraps(vec![true; 10]), CursorOp::Back(3));
    assert_eq!(pos(&t), (2, 14, false), "mutation: stops at row <= top");
}

#[test]
fn extended_reverse_wrap_from_right_of_the_margins_steps_left_in_place() {
    let mut t = term(10, 80);
    t.modes.set(Mode::ReverseWrapExtended, true);
    margins(&mut t, 0, 9, 0, 50);
    at(&mut t, 3, 70);
    cursor::apply_move(&mut t, &Wraps(vec![false; 10]), CursorOp::Back(1));
    assert_eq!(
        pos(&t),
        (3, 69, false),
        "mutation: linear index wraps to the next row"
    );
    cursor::apply_move(&mut t, &Wraps(vec![false; 10]), CursorOp::Back(19));
    assert_eq!(pos(&t), (3, 50, false));
    cursor::apply_move(&mut t, &Wraps(vec![false; 10]), CursorOp::Back(52));
    assert_eq!(
        pos(&t),
        (2, 49, false),
        "walks up through the band after the margin"
    );
}

#[test]
fn extended_reverse_wrap_floods_agree_with_single_steps_from_every_start() {
    let w = Wraps(vec![false; 6]);
    for (row, col) in [(1, 3), (3, 4), (4, 9), (2, 5)] {
        for count in [1u16, 7, 40, 200, 9999, u16::MAX] {
            let build = || {
                let mut t = term(6, 15);
                t.modes.set(Mode::ReverseWrapExtended, true);
                margins(&mut t, 1, 4, 3, 9);
                at(&mut t, row, col);
                t
            };
            let (mut a, mut b) = (build(), build());
            cursor::apply_move(&mut a, &w, CursorOp::Back(count));
            // Inside the band every single step is the same walk, whatever the count.
            for _ in 0..count.min(5000) {
                cursor::apply_move(&mut b, &w, CursorOp::Back(1));
            }
            if count <= 5000 {
                assert_eq!(pos(&a), pos(&b), "start ({row},{col}) count {count}");
            }
        }
    }
}
