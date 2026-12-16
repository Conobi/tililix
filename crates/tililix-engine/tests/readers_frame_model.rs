//! Incremental capture equals full capture over random operation streams.

mod frame_support;

use frame_support::*;
use proptest::prelude::*;

const ROWS: u16 = 6;
const COLS: u16 = 8;

// proptest's `prop_oneof!` expands to a boxed union that the engine's disallowed-types lint rejects.
#[allow(clippy::disallowed_types)]
fn op() -> impl Strategy<Value = Op> {
    let row = 0..ROWS + 2;
    let col = 0..COLS + 2;
    prop_oneof![
        (row.clone(), col.clone(), 1_u8..12, 0_u8..3).prop_map(|(row, col, len, style)| {
            Op::Ascii {
                row,
                col,
                len,
                style,
            }
        }),
        (row.clone(), col.clone()).prop_map(|(row, col)| Op::Wide { row, col }),
        (row.clone(), col.clone(), 0..COLS + 2).prop_map(|(row, from, len)| Op::EraseCells {
            row,
            from,
            len
        }),
        (row.clone(), 0..ROWS + 2).prop_map(|(row, len)| Op::EraseRows { row, len }),
        (0..ROWS + 2, any::<bool>()).prop_map(|(n, margins)| Op::ScrollUp { n, margins }),
        (0..ROWS + 2, any::<bool>()).prop_map(|(n, margins)| Op::ScrollDown { n, margins }),
        (row.clone(), 0..ROWS + 2).prop_map(|(at, n)| Op::InsertLines { at, n }),
        (row.clone(), 0..ROWS + 2).prop_map(|(at, n)| Op::DeleteLines { at, n }),
        (row.clone(), col.clone(), 0..COLS + 2).prop_map(|(row, col, n)| Op::InsertCells {
            row,
            col,
            n
        }),
        (row.clone(), col.clone(), 0..COLS + 2).prop_map(|(row, col, n)| Op::DeleteCells {
            row,
            col,
            n
        }),
        (row.clone(), any::<bool>()).prop_map(|(row, on)| Op::Wrap { row, on }),
        Just(Op::Switch),
        any::<bool>().prop_map(Op::History),
        (row, col).prop_map(|(row, col)| Op::Cursor { row, col }),
        Just(Op::Colours),
        (0_u8..8).prop_map(Op::Modes),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn incremental_frame_equals_full_capture(
        steps in proptest::collection::vec((op(), any::<bool>()), 1..40)
    ) {
        if let Err(why) = differential(ROWS, COLS, &steps) {
            prop_assert!(false, "{why}");
        }
    }
}
