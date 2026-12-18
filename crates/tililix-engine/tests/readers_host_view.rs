//! Readers never see the engine-owned row hints: not through `row_flags`, not through a captured frame.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod frame_support;

use frame_support::*;
use tililix_engine::readers::frame::Frame;
use tililix_engine::storage::{CellAttrs, StyleId};

const HINTS: u16 = 0x1D0C;

/// Rows that carry every hint: plain ASCII (SIMPLE), styled, a cluster, a wide pair and a spacer head.
fn rig_with_hints() -> Rig {
    let mut rig = Rig::new(6, 6);
    let style = rig.style(3);
    rig.write(0, 0, "abc");
    let g = rig.screen().grid_mut();
    let _ = g.put_ascii(1, 0, b"red", style, CellAttrs::NONE);
    let _ = g.put(2, 0, '世', 2, StyleId::DEFAULT, CellAttrs::NONE);
    g.set_spacer_head(3);
    rig
}

#[test]
fn the_rows_do_carry_hints_underneath() {
    let mut rig = rig_with_hints();
    let g = rig.screen().grid_mut();
    assert!(g.hint_flags(0).simple());
    assert!(g.hint_flags(1).styled());
    assert!(g.hint_flags(2).has_wide());
    assert!(g.hint_flags(3).has_spacer_head());
    assert!((0..4).all(|r| g.hint_flags(r).bits() & HINTS != 0));
}

#[test]
fn the_public_row_flags_hide_every_engine_bit() {
    let mut rig = rig_with_hints();
    let g = rig.screen().grid_mut();
    for r in 0..6 {
        assert_eq!(g.row_flags(r).bits() & HINTS, 0, "row {r}");
    }
}

#[test]
fn a_captured_frame_hides_every_engine_bit() {
    let mut rig = rig_with_hints();
    let mut frame = Frame::new();
    rig.capture(&mut frame);
    for r in 0..6 {
        assert_eq!(frame.row(r).flags().bits() & HINTS, 0, "row {r}");
    }
}
