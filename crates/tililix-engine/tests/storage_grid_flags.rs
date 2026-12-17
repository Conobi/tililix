//! The row hints (`HAS_SPACER_HEAD`, `HAS_WIDE`, `PLAIN_TEXT`) hold after every operation.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use proptest::prelude::*;
use tililix_engine::storage::{
    CellAttrs, Color, CursorTrack, Fill, FillKind, Grid, PromptRedraw, Region, ResizeOpts,
    RowFlags, Screen, ScreenKey, Semantic, Size, Style, StyleId, TableBudgets, Tables,
};
use tililix_engine::unicode::Printable;

const ST: StyleId = StyleId::DEFAULT;

#[derive(Clone, Debug)]
enum Op {
    Put {
        row: u16,
        col: u16,
        wide: bool,
        style: u8,
        prot: bool,
    },
    Ascii {
        row: u16,
        col: u16,
        len: u8,
        style: u8,
        prot: bool,
    },
    Mixed {
        row: u16,
        col: u16,
        style: u8,
    },
    Cluster {
        row: u16,
        col: u16,
        wide: bool,
        style: u8,
    },
    Extend {
        row: u16,
        col: u16,
    },
    Widen {
        row: u16,
        col: u16,
    },
    Narrow {
        row: u16,
        col: u16,
    },
    Head {
        row: u16,
        style: u8,
    },
    EraseCells {
        row: u16,
        start: u16,
        end: u16,
        style: u8,
        selective: bool,
    },
    EraseRows {
        from: u16,
        to: u16,
        style: u8,
    },
    Insert {
        row: u16,
        col: u16,
        n: u16,
    },
    Delete {
        row: u16,
        col: u16,
        n: u16,
    },
    HostFlags {
        row: u16,
        bits: u16,
    },
    /// IL / DL over the full width: whole rows move and take their hints along.
    Lines {
        at: u16,
        n: u16,
        delete: bool,
    },
    /// SU / SD in a region: with margins the band's cells are copied row to row, a full-width one
    /// rotates the rows and recycles the ones that leave into the spare pool.
    Scroll {
        top: u16,
        bottom: u16,
        left: u16,
        right: u16,
        n: u16,
        up: bool,
        style: u8,
    },
    /// A resize, which rebuilds the rows from their cells (and reflows them when asked).
    Resize {
        rows: u16,
        cols: u16,
        reflow: bool,
    },
}

#[allow(clippy::disallowed_types)] // proptest's prop_oneof! builds its strategies behind std::sync::Arc
fn op() -> impl Strategy<Value = Op> {
    let (r, c, s) = (0..5_u16, 0..8_u16, 0..2_u8);
    let c2 = 0..8_u16;
    prop_oneof![
        4 => (r.clone(), c.clone(), any::<bool>(), s.clone(), prop::bool::weighted(0.1))
            .prop_map(|(row, col, wide, style, prot)| Op::Put { row, col, wide, style, prot }),
        4 => (r.clone(), c.clone(), 0..9_u8, s.clone(), prop::bool::weighted(0.1))
            .prop_map(|(row, col, len, style, prot)| Op::Ascii { row, col, len, style, prot }),
        3 => (r.clone(), c.clone(), s.clone()).prop_map(|(row, col, style)| Op::Mixed { row, col, style }),
        2 => (r.clone(), c.clone(), any::<bool>(), s.clone())
            .prop_map(|(row, col, wide, style)| Op::Cluster { row, col, wide, style }),
        1 => (r.clone(), c.clone()).prop_map(|(row, col)| Op::Extend { row, col }),
        1 => (r.clone(), c.clone()).prop_map(|(row, col)| Op::Widen { row, col }),
        1 => (r.clone(), c.clone()).prop_map(|(row, col)| Op::Narrow { row, col }),
        1 => (r.clone(), s.clone()).prop_map(|(row, style)| Op::Head { row, style }),
        2 => (r.clone(), c.clone(), c.clone(), s.clone(), any::<bool>())
            .prop_map(|(row, start, end, style, selective)| Op::EraseCells { row, start, end, style, selective }),
        1 => (r.clone(), r.clone(), s.clone()).prop_map(|(from, to, style)| Op::EraseRows { from, to, style }),
        1 => (r.clone(), c.clone(), 0..4_u16).prop_map(|(row, col, n)| Op::Insert { row, col, n }),
        1 => (r.clone(), c.clone(), 0..4_u16).prop_map(|(row, col, n)| Op::Delete { row, col, n }),
        1 => (r.clone(), 0..0x2000_u16).prop_map(|(row, bits)| Op::HostFlags { row, bits }),
        2 => (r.clone(), 0..4_u16, any::<bool>()).prop_map(|(at, n, delete)| Op::Lines { at, n, delete }),
        3 => (r.clone(), r.clone(), (c.clone(), c2), 0..4_u16, any::<bool>(), 0..2_u8)
            .prop_map(|(a, b, (x, y), n, up, style)| Op::Scroll {
                top: a.min(b),
                bottom: a.max(b),
                left: x.min(y),
                right: x.max(y),
                n,
                up,
                style,
            }),
        1 => (2..7_u16, 3..11_u16, any::<bool>()).prop_map(|(rows, cols, reflow)| Op::Resize { rows, cols, reflow }),
    ]
}

fn attrs(prot: bool) -> CellAttrs {
    CellAttrs {
        protected: prot,
        semantic: Semantic::None,
    }
}

/// Applies `o` to the screen: the row-shifting and rebuilding operations here, the cell writers below.
fn apply(s: &mut Screen, t: &mut Tables, styles: [StyleId; 2], o: &Op) {
    match *o {
        Op::Lines { at, n, delete } => {
            let region = Region::full(s.grid().size());
            let _ = if delete {
                s.delete_lines(at, n, region, Fill::BLANK)
            } else {
                s.insert_lines(at, n, region, Fill::BLANK)
            };
        }
        Op::Scroll {
            top,
            bottom,
            left,
            right,
            n,
            up,
            style,
        } => {
            let region = Region {
                top,
                bottom,
                left,
                right,
            };
            let fill = Fill::background(styles[usize::from(style)]);
            let _ = if up {
                s.scroll_up(t, region, n, fill)
            } else {
                s.scroll_down(region, n, fill)
            };
        }
        Op::Resize { rows, cols, reflow } => {
            let opts = ResizeOpts {
                reflow,
                pull_history: false,
                prompt: PromptRedraw::None,
            };
            let _ = s.resize(t, Size { rows, cols }, opts, &mut [] as &mut [CursorTrack]);
        }
        _ => apply_cells(s.grid_mut(), t, styles, o),
    }
}

fn apply_cells(g: &mut Grid, t: &mut Tables, styles: [StyleId; 2], o: &Op) {
    let cols = g.cols();
    match *o {
        Op::Put {
            row,
            col,
            wide,
            style,
            prot,
        } => {
            let _ = g.put(
                row,
                col,
                if wide { '世' } else { 'x' },
                if wide { 2 } else { 1 },
                styles[usize::from(style)],
                attrs(prot),
            );
        }
        Op::Ascii {
            row,
            col,
            len,
            style,
            prot,
        } => {
            let text = vec![b'a'; usize::from(len)];
            let _ = g.put_printable(
                row,
                col,
                Printable::prefix_of(&text),
                styles[usize::from(style)],
                attrs(prot),
            );
        }
        Op::Mixed { row, col, style } => {
            let _ = g.put_mixed_run(
                row,
                col,
                u16::MAX,
                "a世b世c",
                styles[usize::from(style)],
                CellAttrs::NONE,
                |c, _| Some(if c == '世' { 2 } else { 1 }),
            );
        }
        Op::Cluster {
            row,
            col,
            wide,
            style,
        } => {
            let _ = g.put_cluster(
                t,
                row,
                col,
                "e\u{301}",
                if wide { 2 } else { 1 },
                styles[usize::from(style)],
                CellAttrs::NONE,
            );
        }
        Op::Extend { row, col } => {
            let _ = g.extend_cell(t, row, col, '\u{301}');
        }
        Op::Widen { row, col } => {
            let _ = g.widen_to_wide(row, col);
        }
        Op::Narrow { row, col } => g.narrow_to_narrow(row, col),
        Op::Head { row, style } => {
            g.set_spacer_head_with(row, styles[usize::from(style)], CellAttrs::NONE)
        }
        Op::EraseCells {
            row,
            start,
            end,
            style,
            selective,
        } => {
            let kind = if selective {
                FillKind::UnprotectedOnly
            } else {
                FillKind::All
            };
            g.erase_cells(
                row,
                start..end,
                Fill {
                    style: styles[usize::from(style)],
                    kind,
                },
            );
        }
        Op::EraseRows { from, to, style } => {
            g.erase_rows(from..to, Fill::background(styles[usize::from(style)]))
        }
        Op::Insert { row, col, n } => g.insert_cells(row, col, n, cols - 1, Fill::BLANK),
        Op::Delete { row, col, n } => g.delete_cells(row, col, n, cols - 1, Fill::BLANK),
        Op::HostFlags { row, bits } => {
            if let Some(flags) = RowFlags::from_bits(bits) {
                g.set_row_flags(row, flags);
            }
        }
        // Handled by `apply`, which holds the screen.
        Op::Lines { .. } | Op::Scroll { .. } | Op::Resize { .. } => {}
    }
}

fn setup() -> (Grid, Tables, [StyleId; 2]) {
    let mut t = Tables::new(TableBudgets::default(), 1);
    let red = t.intern_style(Style {
        fg: Color::Palette(1),
        ..Style::default()
    });
    (Grid::new(Size { rows: 4, cols: 8 }).unwrap(), t, [ST, red])
}

/// A history-less screen over the same tables: rows that scroll off are recycled, not kept.
fn screen_setup() -> (Screen, Tables, [StyleId; 2]) {
    let (g, t, styles) = setup();
    let mut s = Screen::new(ScreenKey::Primary, g.size()).unwrap();
    s.set_history(false);
    (s, t, styles)
}

proptest! {
    #[test]
    fn after_every_operation_the_hints_are_supersets_and_plain_text_is_certain(
        ops in proptest::collection::vec(op(), 1..60)
    ) {
        let (mut s, mut t, styles) = screen_setup();
        for o in &ops {
            apply(&mut s, &mut t, styles, o);
            prop_assert_eq!(s.grid().validate(&t), Ok(()), "after {:?}", o);
        }
    }
}

#[test]
fn a_cluster_clears_plain_text_and_a_wide_write_sets_has_wide_and_keeps_it() {
    // Key mutations: PLAIN_TEXT not cleared by put_cluster; HAS_WIDE not set by a wide put.
    let mut t = Tables::new(TableBudgets::default(), 1);
    let mut g = Grid::new(Size { rows: 2, cols: 8 }).unwrap();
    let _ = g.put(0, 0, '世', 2, ST, CellAttrs::NONE);
    let f = g.row_flags(0);
    assert!(f.has_wide() && f.plain_text() && !f.simple() && !f.has_spacer_head());
    let _ = g.put_cluster(&mut t, 0, 4, "e\u{301}", 1, ST, CellAttrs::NONE);
    assert!(!g.row_flags(0).plain_text() && g.row_flags(0).has_wide());
}

#[test]
fn a_spacer_head_is_kept_by_the_overwrite_of_another_cell() {
    // Key mutation: HAS_SPACER_HEAD cleared when another cell of the row is overwritten.
    let mut g = Grid::new(Size { rows: 2, cols: 4 }).unwrap();
    g.set_spacer_head(0);
    let _ = g.put(0, 1, 'x', 1, ST, CellAttrs::NONE);
    assert!(g.row_flags(0).has_spacer_head());
}

#[test]
fn a_style_change_ends_plain_text_and_a_blanked_row_has_no_wide_hints() {
    // Key mutation: a style change leaves PLAIN_TEXT set.
    let (mut g, t, styles) = setup();
    let _ = g.put(0, 0, 'a', 1, ST, CellAttrs::NONE);
    let _ = g.put(0, 1, 'b', 1, styles[1], CellAttrs::NONE);
    assert!(!g.row_flags(0).plain_text());
    let _ = g.put(1, 0, '世', 2, styles[1], CellAttrs::NONE);
    assert!(g.row_flags(1).plain_text() && g.row_flags(1).has_wide());
    g.set_spacer_head(2);
    g.erase_rows(0..4, Fill::BLANK);
    for r in 0..4 {
        let f = g.row_flags(r);
        assert!(
            f.simple() && f.plain_text() && !f.has_wide() && !f.has_spacer_head(),
            "row {r}"
        );
    }
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_styled_wide_row_keeps_plain_text_and_exposes_its_one_style() {
    // Key mutation: `put_content` forgets to record the row's text style.
    let (mut g, t, styles) = setup();
    let _ = g.put(0, 0, '世', 2, styles[1], CellAttrs::NONE);
    let _ = g.put(0, 2, 'x', 1, styles[1], CellAttrs::NONE);
    assert!(g.row_flags(0).plain_text() && !g.row_flags(0).simple());
    assert_eq!(g.row_text_style(0), styles[1]);
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn breaking_a_pair_in_a_styled_row_leaves_a_blank_and_ends_plain_text() {
    // Key mutation: the orphan blank of a broken pair keeps PLAIN_TEXT in a styled row.
    let (mut g, t, styles) = setup();
    let _ = g.put(0, 0, '世', 2, styles[1], CellAttrs::NONE);
    let _ = g.put(0, 2, 'x', 1, styles[1], CellAttrs::NONE);
    let _ = g.put(0, 1, 'y', 1, styles[1], CellAttrs::NONE);
    assert!(!g.row_flags(0).plain_text());
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn the_host_cannot_set_or_clear_the_row_hints() {
    let (mut g, t, _) = setup();
    let _ = g.put(0, 0, '世', 2, ST, CellAttrs::NONE);
    let before = g.row_flags(0);
    g.set_row_flags(0, RowFlags::from_bits(0x1C00).unwrap());
    assert_eq!(g.row_flags(0), before);
    g.set_row_flags(0, RowFlags::from_bits(0).unwrap());
    assert_eq!(g.row_flags(0), before);
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_spacer_head_in_a_styled_row_is_not_plain_and_a_blanked_one_in_a_default_row_is() {
    // Key mutation: a head in a styled plain row stays plain, and clearing `wrap` then leaves a blank in it.
    let (mut g, t, styles) = setup();
    let _ = g.put_printable(
        0,
        0,
        Printable::prefix_of(b"abcdefg"),
        styles[1],
        CellAttrs::NONE,
    );
    g.set_spacer_head_with(0, styles[1], CellAttrs::NONE);
    assert!(!g.row_flags(0).plain_text());
    let _ = g.put_printable(1, 0, Printable::prefix_of(b"abcdefg"), ST, CellAttrs::NONE);
    g.set_spacer_head(1);
    assert!(g.row_flags(1).plain_text() && g.row_flags(1).has_spacer_head());
    g.set_row_flags(1, RowFlags::from_bits(0).unwrap());
    assert!(!g.row_flags(1).wrap() && g.row_flags(1).plain_text());
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_band_copy_carries_a_wide_pair_and_its_hint_to_the_row_below() {
    // Key mutation: `finish_copy` drops the source's HAS_WIDE.
    let (mut s, t, styles) = screen_setup();
    let _ = s.grid_mut().put(0, 2, '世', 2, ST, CellAttrs::NONE);
    assert!(!s.grid().row_flags(1).has_wide());
    let band = Region {
        top: 0,
        bottom: 1,
        left: 1,
        right: 4,
    };
    let _ = s.scroll_down(band, 1, Fill::background(styles[0]));
    assert!(s.grid().row_flags(1).has_wide());
    assert_eq!(s.grid().validate(&t), Ok(()));
}

#[test]
fn a_band_copy_breaks_a_pair_the_band_edge_cuts_and_keeps_the_hints_true() {
    let (mut s, t, styles) = screen_setup();
    // The pair at columns 3 and 4 straddles the band's right edge (column 3).
    let _ = s.grid_mut().put(0, 3, '世', 2, ST, CellAttrs::NONE);
    let band = Region {
        top: 0,
        bottom: 1,
        left: 0,
        right: 3,
    };
    let _ = s.scroll_down(band, 1, Fill::background(styles[0]));
    assert_eq!(s.grid().validate(&t), Ok(()));
    let _ = s.scroll_up(&t, band, 1, Fill::BLANK);
    assert_eq!(s.grid().validate(&t), Ok(()));
}

#[test]
fn insert_and_delete_lines_move_a_wide_row_with_its_hint() {
    let (mut s, t, _) = screen_setup();
    let _ = s.grid_mut().put(1, 0, '世', 2, ST, CellAttrs::NONE);
    let full = Region::full(s.grid().size());
    let _ = s.insert_lines(0, 1, full, Fill::BLANK);
    assert!(s.grid().row_flags(2).has_wide() && !s.grid().row_flags(1).has_wide());
    let _ = s.delete_lines(0, 2, full, Fill::BLANK);
    assert!(s.grid().row_flags(0).has_wide());
    assert_eq!(s.grid().validate(&t), Ok(()));
}

#[test]
fn a_recycled_row_comes_back_with_no_hints_and_a_resize_derives_them() {
    // Key mutations: a recycled row keeps HAS_WIDE; `mint_row` leaves HAS_WIDE clear.
    let (mut s, mut t, _) = screen_setup();
    let _ = s.grid_mut().put(0, 0, '世', 2, ST, CellAttrs::NONE);
    let full = Region::full(s.grid().size());
    // The wide row leaves the grid into the spare pool, and the blank row that follows reuses it.
    let _ = s.scroll_up(&t, full, 1, Fill::BLANK);
    let _ = s.scroll_up(&t, full, 3, Fill::BLANK);
    for r in 0..4 {
        let f = s.grid().row_flags(r);
        assert!(!f.has_wide() && f.simple(), "row {r}");
    }
    let _ = s.grid_mut().put(0, 2, '世', 2, ST, CellAttrs::NONE);
    let opts = ResizeOpts {
        reflow: false,
        pull_history: false,
        prompt: PromptRedraw::None,
    };
    let to = Size { rows: 4, cols: 6 };
    s.resize(&mut t, to, opts, &mut [] as &mut [CursorTrack])
        .unwrap();
    assert!(s.grid().row_flags(0).has_wide());
    assert_eq!(s.grid().validate(&t), Ok(()));
}

#[test]
fn a_resize_leaves_no_spacer_head_in_a_row_the_host_kept_out_of_the_reflow() {
    // Key mutation: `place_line` keeps the head of a no-reflow row when it pads the row to the new width.
    let (mut s, mut t, _) = screen_setup();
    s.grid_mut()
        .set_row_flags(2, RowFlags::from_bits(4224).unwrap());
    s.grid_mut().set_spacer_head_with(2, ST, CellAttrs::NONE);
    let opts = ResizeOpts {
        reflow: true,
        pull_history: false,
        prompt: PromptRedraw::None,
    };
    let to = Size { rows: 2, cols: 9 };
    s.resize(&mut t, to, opts, &mut [] as &mut [CursorTrack])
        .unwrap();
    assert_eq!(s.grid().validate(&t), Ok(()));
}
