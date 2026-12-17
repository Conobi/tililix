//! REP past one screen leaves the live screen and the cursor where the same number of single prints do.

use crate::engine::rig::Rig;

fn single(rows: u16, cols: u16, scalar: char, copies: usize) -> Rig {
    let mut rig = Rig::new(rows, cols);
    rig.feed(b"\x1b[?2027h");
    rig.feed(scalar.to_string().repeat(copies).as_bytes());
    rig
}

fn repeated(rows: u16, cols: u16, scalar: char, count: usize) -> Rig {
    let mut rig = Rig::new(rows, cols);
    rig.feed(b"\x1b[?2027h");
    rig.feed(scalar.to_string().as_bytes());
    rig.feed(format!("\x1b[{count}b").as_bytes());
    rig
}

#[test]
fn a_repeat_past_one_screen_equals_single_prints() {
    for (rows, cols) in [(3, 7), (4, 5), (5, 20)] {
        let steady = usize::from(rows) * usize::from(cols) + usize::from(cols);
        for scalar in ['f', '\u{4E2D}', '\u{1F1F8}', '\u{e9}'] {
            for count in (steady - 3..steady + 3 * usize::from(cols) + 3).chain([100, 300]) {
                let (want, got) = (
                    single(rows, cols, scalar, count + 1),
                    repeated(rows, cols, scalar, count),
                );
                assert_eq!(
                    got.rows_text(),
                    want.rows_text(),
                    "{rows}x{cols} {scalar:?} REP {count}"
                );
                assert_eq!(
                    got.cursor(),
                    want.cursor(),
                    "{rows}x{cols} {scalar:?} REP {count}"
                );
            }
        }
    }
}
