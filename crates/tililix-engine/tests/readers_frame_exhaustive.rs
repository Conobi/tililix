//! Every short operation sequence on a 3x4 screen, with every capture placement, checked by the
//! same differential as the property test. Small scope: three rows are enough for a run, a
//! boundary row and a wrapped pair; four columns hold a wide character and a blank.

mod frame_support;

use frame_support::*;

const ROWS: u16 = 3;
const COLS: u16 = 4;

fn ops() -> Vec<Op> {
    vec![
        Op::Ascii {
            row: 0,
            col: 0,
            len: 3,
            style: 0,
        },
        Op::Ascii {
            row: 2,
            col: 1,
            len: 2,
            style: 1,
        },
        Op::Wide { row: 1, col: 3 },
        Op::EraseRows { row: 1, len: 1 },
        Op::ScrollUp {
            n: 1,
            margins: false,
        },
        Op::ScrollDown {
            n: 1,
            margins: false,
        },
        Op::InsertLines { at: 1, n: 1 },
        Op::DeleteLines { at: 0, n: 1 },
        Op::Wrap { row: 1, on: true },
        Op::Wrap { row: 1, on: false },
        Op::Switch,
    ]
}

fn walk(len: usize, masks: &[u8], ops: &[Op], prefix: &mut Vec<Op>, runs: &mut usize) {
    if prefix.len() == len {
        for &mask in masks {
            let steps: Vec<(Op, bool)> = prefix
                .iter()
                .enumerate()
                .map(|(i, op)| (op.clone(), mask >> i & 1 == 1))
                .collect();
            if let Err(why) = differential(ROWS, COLS, &steps) {
                panic!("{why}\nsequence {prefix:?} mask {mask:b}");
            }
            *runs += 1;
        }
        return;
    }
    for op in ops {
        prefix.push(op.clone());
        walk(len, masks, ops, prefix, runs);
        prefix.pop();
    }
}

#[test]
fn every_sequence_up_to_three_ops_with_every_capture_placement() {
    let ops = ops();
    let mut runs = 0;
    for len in 1..=3_usize {
        let masks: Vec<u8> = (0..1_u8 << len).collect();
        walk(len, &masks, &ops, &mut Vec::new(), &mut runs);
    }
    // 11 + 11^2 + 11^3 sequences with 2, 4 and 8 placements.
    assert_eq!(runs, 11 * 2 + 121 * 4 + 1331 * 8);
}

#[test]
fn every_sequence_of_four_ops_captured_after_each_op_and_only_at_the_end() {
    let ops = ops();
    let mut runs = 0;
    walk(4, &[0b1111, 0b0000], &ops, &mut Vec::new(), &mut runs);
    assert_eq!(runs, 11 * 11 * 11 * 11 * 2);
}
