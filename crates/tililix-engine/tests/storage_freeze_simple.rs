//! The SIMPLE fast path and the slow path freeze to the same bytes.

use tililix_engine::storage::{
    CellAttrs, Color, Fill, FrozenLine, Region, RowFlags, Screen, ScreenKey, Size, Style, StyleId,
    TableBudgets, Tables,
};

const NONE: CellAttrs = CellAttrs::NONE;

fn world(cols: u16) -> (Screen, Tables) {
    (
        Screen::new(ScreenKey::Primary, Size { rows: 2, cols }).expect("screen"),
        Tables::new(TableBudgets::default(), 3),
    )
}

/// How a test row is written: the same cells through two writers.
#[derive(Clone, Copy, Debug)]
struct Spec {
    /// Bytes in `0x20..=0x7E` at columns `0..len`, with `gap` blank columns inside it.
    len: u16,
    gap: Option<u16>,
    styled: bool,
    wrap: bool,
    trailing_blanks: bool,
}

fn write_simple(s: &mut Screen, t: &mut Tables, spec: Spec) {
    let st = if spec.styled {
        t.intern_style(Style {
            bg: Color::Palette(2),
            ..Style::default()
        })
    } else {
        StyleId::DEFAULT
    };
    let text: Vec<u8> = (0..spec.len)
        .map(|i| {
            if spec.trailing_blanks && i + 2 >= spec.len {
                b' '
            } else {
                b'a' + (i % 20) as u8
            }
        })
        .collect();
    s.grid_mut().put_ascii(0, 0, &text, st, NONE);
    if let Some(g) = spec.gap {
        s.grid_mut()
            .erase_cells(0, g..g + 1, tililix_engine::storage::Fill::BLANK);
    }
    if spec.wrap {
        s.grid_mut()
            .set_row_flags(0, RowFlags::EMPTY.with_wrap(true));
    }
}

/// Same cells, but through `put`, which clears SIMPLE and forces the slow path.
fn write_slow(s: &mut Screen, t: &mut Tables, spec: Spec) {
    write_simple(s, t, spec);
    // Force the slow path: write one cell through `put` with its own content.
    let c = s.grid().row_cells(0)[0];
    if let Some(ch) = c.scalar() {
        let _ = s.grid_mut().put(0, 0, ch, 1, c.style(), NONE);
    }
}

fn freeze(s: &mut Screen, t: &Tables) -> (Vec<FrozenLine>, u64) {
    let full = Region::full(s.size());
    let before = s.frozen().counters().simple_rows;
    s.scroll_up(t, full, 1, Fill::BLANK);
    s.settle(t);
    let simple = s.frozen().counters().simple_rows - before;
    let f = s.frozen();
    let mut out = Vec::new();
    let mut id = f.first_line();
    while id < f.frozen_end() {
        out.push(f.line(id).unwrap().unwrap());
        id = id.saturating_add(1);
    }
    (out, simple)
}

/// Axes varied: cols 1..=6, text length 0..=cols, an interior gap, styled or not, wrap or
/// not, trailing blanks or not (all combinations). Axes fixed: one row per case and
/// default `FreezeLimits` (limits change cuts and seals, which the piece tests cover), ASCII
/// text (the SIMPLE invariant admits nothing else), no marks (SIMPLE rows carry none).
/// Catches: dropping the `extent == cols` guard on wrap rows; trimming in the simple path with
/// a non-default text style; mapping an empty cell to nothing instead of a space.
#[test]
fn simple_path_equals_slow_path() {
    let (mut cases, mut simple_taken) = (0, 0);
    for cols in 1..=6_u16 {
        for len in 0..=cols {
            for gap in std::iter::once(None).chain((0..len).map(Some)) {
                for styled in [false, true] {
                    for wrap in [false, true] {
                        for trailing_blanks in [false, true] {
                            let spec = Spec {
                                len,
                                gap,
                                styled,
                                wrap,
                                trailing_blanks,
                            };
                            let (mut a, mut ta) = world(cols);
                            let (mut b, mut tb) = world(cols);
                            write_simple(&mut a, &mut ta, spec);
                            write_slow(&mut b, &mut tb, spec);
                            let (x, via_simple) = freeze(&mut a, &ta);
                            let (y, via_slow) = freeze(&mut b, &tb);
                            assert_eq!(x, y, "{spec:?} cols {cols}");
                            // An empty row has no cell to re-put, so its twin cannot be forced off the fast path.
                            assert!(
                                spec.len == 0 || via_slow == 0,
                                "the slow twin must not take the fast path"
                            );
                            simple_taken += via_simple;
                            cases += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(cases > 500, "the grid of cases ran ({cases})");
    assert!(
        simple_taken > 100,
        "the fast path must actually run ({simple_taken})"
    );
}
