//! The live grid equals a plain-vector model after every operation, and every changed row is stamped.

mod grid_support;

use grid_support::{apply, read, Model, Op};
use proptest::prelude::*;
use tililix_engine::storage::{
    changed_since, Color, Screen, ScreenKey, Size, Style, StyleId, TableBudgets, Tables,
};

#[allow(clippy::disallowed_types)] // proptest's prop_oneof! builds its strategies behind std::sync::Arc
fn op(rows: u16, cols: u16) -> impl Strategy<Value = Op> {
    let (r, c) = (0..rows + 1, 0..cols + 2);
    prop_oneof![
        3 => (r.clone(), c.clone(), 0..12_u8, 0..4_u8).prop_map(|(row, col, len, style)| Op::Ascii { row, col, len, style }),
        2 => (r.clone(), c.clone(), 0..4_u8).prop_map(|(row, col, style)| Op::Wide { row, col, style }),
        2 => (r.clone(), c.clone(), c.clone(), 0..4_u8).prop_map(|(row, start, end, style)| Op::EraseCells { row, start, end, style }),
        1 => (r.clone(), r.clone(), 0..4_u8).prop_map(|(from, to, style)| Op::EraseRows { from, to, style }),
        2 => (0..rows + 2).prop_map(|n| Op::ScrollUp { n }),
        1 => (0..rows + 2).prop_map(|n| Op::ScrollDown { n }),
        1 => (r.clone(), 0..rows + 2).prop_map(|(at, n)| Op::Il { at, n }),
        1 => (r.clone(), 0..rows + 2).prop_map(|(at, n)| Op::Dl { at, n }),
        1 => (r, any::<bool>(), any::<bool>()).prop_map(|(row, wrap, cont)| Op::Chain { row, wrap, cont }),
    ]
}

fn run(rows: u16, cols: u16, ops: &[Op]) {
    let mut screen = Screen::new(ScreenKey::Primary, Size { rows, cols }).unwrap();
    let mut tables = Tables::new(TableBudgets::default(), 5);
    let styles: Vec<StyleId> = (1..=4)
        .map(|n| {
            tables.intern_style(Style {
                bg: Color::Palette(n),
                ..Style::default()
            })
        })
        .collect();
    let mut model = Model::new(usize::from(rows), usize::from(cols));
    for (i, op) in ops.iter().enumerate() {
        let seen = screen.begin_capture();
        let before: Vec<_> = (0..rows)
            .map(|r| {
                let row = screen.grid().live_row(r).unwrap();
                (row.uid, row.cells.to_vec(), row.flags)
            })
            .collect();
        apply(op, &mut screen, &tables, &mut model, &styles);
        assert_eq!(read(screen.grid()), model, "op {i} {op:?}");
        assert_eq!(screen.grid().validate(&tables), Ok(()), "op {i} {op:?}");
        for r in 0..rows {
            let row = screen.grid().live_row(r).unwrap();
            let moved_or_same = before.iter().find(|(uid, ..)| *uid == row.uid);
            let unchanged = moved_or_same
                .is_some_and(|(_, cells, flags)| *cells == row.cells && *flags == row.flags);
            if !unchanged {
                assert!(
                    changed_since(row.changed_at, seen),
                    "op {i} {op:?}: row {r} changed without a newer stamp"
                );
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn live_grid_equals_model_after_every_operation(ops in proptest::collection::vec(op(5, 6), 1..40)) {
        run(5, 6, &ops);
    }

    #[test]
    fn a_narrow_grid_equals_the_model_too(ops in proptest::collection::vec(op(4, 2), 1..40)) {
        run(4, 2, &ops);
    }
}
