//! Encoding an action and decoding the bytes gives the action back (counts and coordinates).
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod decode_support;

use decode_support::{is, one};
use proptest::prelude::*;
use tililix_engine::parser::{Action, CursorOp, EditOp, MarginOp, ScrollOp};

/// Test-only encoder for the count and coordinate families.
fn encode(action: &Action<'_>) -> Vec<u8> {
    match action {
        Action::Cursor(CursorOp::Up(n)) => format!("\x1b[{n}A"),
        Action::Cursor(CursorOp::Down(n)) => format!("\x1b[{n}B"),
        Action::Cursor(CursorOp::Position { row, col }) => format!("\x1b[{row};{col}H"),
        Action::Edit(EditOp::InsertLines(n)) => format!("\x1b[{n}L"),
        Action::Scroll(ScrollOp::Up(n)) => format!("\x1b[{n}S"),
        Action::Margins(MarginOp::TopBottom {
            top: Some(t),
            bottom: Some(b),
        }) => format!("\x1b[{t};{b}r"),
        other => panic!("not encodable: {other:?}"),
    }
    .into_bytes()
}

proptest! {
    #[test]
    fn registry_round_trip(n in 1u16..=u16::MAX, m in 1u16..=u16::MAX) {
        for action in [
            Action::Cursor(CursorOp::Up(n)),
            Action::Cursor(CursorOp::Down(m)),
            Action::Cursor(CursorOp::Position { row: n, col: m }),
            Action::Edit(EditOp::InsertLines(n)),
            Action::Scroll(ScrollOp::Up(m)),
            Action::Margins(MarginOp::TopBottom { top: Some(n), bottom: Some(m) }),
        ] {
            prop_assert_eq!(one(&encode(&action)), is(Ok(action.clone())));
        }
    }
}
