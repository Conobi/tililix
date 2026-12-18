//! Hostile arguments: every one is refused or clamped, never a panic, never a broken grid.

use tililix_engine::storage::{
    CellAttrs, ClusterBudget, Color, ExtendResult, Fill, Grid, PutOutcome, Region, RowFlags,
    Screen, ScreenKey, ScreenSet, Semantic, Size, SizeError, Style, StyleId, TableBudgets, Tables,
};

const D: StyleId = StyleId::DEFAULT;
const NONE: CellAttrs = CellAttrs::NONE;

fn tables() -> Tables {
    Tables::new(TableBudgets::default(), 2)
}

#[test]
fn sizes_over_the_cell_cap_are_refused_before_any_allocation() {
    for (rows, cols) in [(u16::MAX, u16::MAX), (4097, 8192), (8192, 4097)] {
        assert!(
            matches!(Grid::new(Size { rows, cols }), Err(SizeError::TooLarge)),
            "{rows}x{cols}"
        );
        assert!(Screen::new(ScreenKey::Primary, Size { rows, cols }).is_err());
        assert!(ScreenSet::new(Size { rows, cols }, TableBudgets::default(), 1).is_err());
    }
    assert!(Grid::new(Size {
        rows: 1,
        cols: u16::MAX
    })
    .is_ok());
    assert!(Grid::new(Size {
        rows: u16::MAX,
        cols: 1
    })
    .is_ok());
}

#[test]
fn every_coordinate_argument_at_the_extremes_is_harmless() {
    let t = tables();
    let extremes = [0_u16, 1, 4, 5, u16::MAX - 1, u16::MAX];
    let mut s = Screen::new(ScreenKey::Primary, Size { rows: 5, cols: 4 }).unwrap();
    let _ = s.grid_mut().put_ascii(0, 0, b"abcd", D, NONE);
    for &a in &extremes {
        for &b in &extremes {
            let g = s.grid_mut();
            let _ = g.put_ascii(a, b, b"zz", D, NONE);
            let _ = g.put(a, b, '日', 2, D, NONE);
            let _ = g.widen_to_wide(a, b);
            g.narrow_to_narrow(a, b);
            g.set_spacer_head(a);
            g.erase_cells(a, b..a, Fill::BLANK);
            g.erase_cells(a, a..b, Fill::BLANK);
            g.erase_rows(a..b, Fill::BLANK);
            g.insert_cells(a, b, a, b, Fill::BLANK);
            g.delete_cells(a, b, a, b, Fill::BLANK);
            g.set_row_flags(a, RowFlags::EMPTY);
            let _ = g.cell(a, b);
            let region = Region {
                top: a,
                bottom: b,
                left: a,
                right: b,
            };
            let _ = s.scroll_up(&tables(), region, a, Fill::BLANK);
            let _ = s.scroll_down(region, b, Fill::BLANK);
            let _ = s.insert_lines(a, b, region, Fill::BLANK);
            let _ = s.delete_lines(a, b, region, Fill::BLANK);
            let _ = s.pos_of_cell(a, b);
            assert_eq!(s.grid().validate(&t), Ok(()), "a={a} b={b}");
        }
    }
}

#[test]
fn a_scroll_of_every_row_of_a_tall_screen_saturates_the_delta() {
    let mut s = Screen::new(
        ScreenKey::Primary,
        Size {
            rows: 40_000,
            cols: 1,
        },
    )
    .unwrap();
    s.set_max_pending_bytes(1 << 16);
    let up = s.scroll_up(&tables(), Region::full(s.size()), u16::MAX, Fill::BLANK);
    assert_eq!((up.into_history, up.delta), (40_000, i16::MIN));
    let down = s.scroll_down(Region::full(s.size()), u16::MAX, Fill::BLANK);
    assert_eq!(down.delta, i16::MAX);
    assert!(s.pending_bytes() <= 1 << 16);
}

#[test]
fn hostile_row_flags_cannot_set_the_engine_owned_bits() {
    let t = tables();
    assert_eq!(
        RowFlags::from_bits(0xFFFF),
        None,
        "reserved bits are refused"
    );
    let mut g = Grid::new(Size { rows: 2, cols: 6 }).unwrap();
    let _ = g.put(0, 0, '日', 2, D, NONE);
    assert!(!g.hint_flags(0).simple());
    let everything = RowFlags::from_bits(0x1FFF).expect("all defined bits");
    g.set_row_flags(0, everything);
    assert!(!g.hint_flags(0).simple(), "SIMPLE stays off");
    assert!(!g.hint_flags(0).grapheme(), "GRAPHEME stays off");
    assert!(
        !g.hint_flags(0).has_spacer_head(),
        "HAS_SPACER_HEAD stays off"
    );
    g.set_row_flags(1, RowFlags::EMPTY);
    assert!(
        g.hint_flags(1).simple(),
        "and an engine bit that is on stays on"
    );
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn protected_and_semantic_cells_clear_simple() {
    let mut g = Grid::new(Size { rows: 3, cols: 6 }).unwrap();
    let _ = g.put_ascii(0, 0, b"ab", D, NONE);
    let _ = g.put_ascii(
        0,
        2,
        b"c",
        D,
        CellAttrs {
            protected: true,
            semantic: Semantic::None,
        },
    );
    let _ = g.put_ascii(
        1,
        0,
        b"ab",
        D,
        CellAttrs {
            protected: false,
            semantic: Semantic::Prompt,
        },
    );
    let _ = g.put_ascii(2, 0, b"ab", D, NONE);
    assert!(!g.hint_flags(0).simple() && !g.hint_flags(1).simple());
    assert!(g.hint_flags(2).simple());
    assert_eq!(g.validate(&tables()), Ok(()));
}

#[test]
fn control_nul_and_the_largest_scalar_are_stored_as_given() {
    let t = tables();
    let mut g = Grid::new(Size { rows: 1, cols: 8 }).unwrap();
    for (col, ch) in ['\0', '\u{1b}', '\u{7f}', '\u{10ffff}', '\u{fffd}']
        .into_iter()
        .enumerate()
    {
        let col = u16::try_from(col).unwrap();
        assert_eq!(g.put(0, col, ch, 1, D, NONE), PutOutcome::Written);
    }
    assert_eq!(g.cell(0, 0).scalar(), None, "NUL is the empty content");
    assert_eq!(g.cell(0, 3).scalar(), Some('\u{10ffff}'));
    assert_eq!(g.validate(&t), Ok(()));
    assert_eq!(
        g.put_ascii(0, 0, b"\x1b[31m", D, NONE),
        0,
        "an escape never enters put_ascii"
    );
}

#[test]
fn an_oversized_cluster_degrades_to_its_first_scalar() {
    let mut t = tables();
    let mut g = Grid::new(Size { rows: 1, cols: 4 }).unwrap();
    let huge: String = std::iter::once('e')
        .chain(std::iter::repeat_n('\u{301}', 10_000))
        .collect();
    assert_eq!(
        g.put_cluster(&mut t, 0, 0, &huge, 1, D, NONE),
        PutOutcome::Written
    );
    assert_eq!(g.cell(0, 0).scalar(), Some('e'));
    assert_eq!(t.usage().cluster_entries, 0);
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_flood_of_combining_marks_is_bounded_by_the_cluster_caps() {
    let mut t = tables();
    let mut g = Grid::new(Size { rows: 1, cols: 4 }).unwrap();
    let _ = g.put(0, 0, 'a', 1, D, NONE);
    let mut extended = 0_u32;
    for _ in 0..100_000 {
        if g.extend_cell(&mut t, 0, 0, '\u{301}') == ExtendResult::Extended {
            extended += 1;
        }
    }
    assert_eq!(extended, 64);
    assert!(
        t.usage().cluster_bytes <= 64 * 260,
        "one cell cannot grow the pool past one cluster per step"
    );
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_flood_of_distinct_clusters_stops_at_the_pool_budget() {
    let mut t = Tables::new(
        TableBudgets {
            clusters: ClusterBudget {
                max_entries: 8,
                max_bytes: 4096,
            },
            ..TableBudgets::default()
        },
        2,
    );
    let mut g = Grid::new(Size { rows: 1, cols: 4 }).unwrap();
    for i in 0..2_000_u32 {
        let text = format!("{}\u{301}", char::from_u32(0x4e00 + i).unwrap());
        assert_eq!(
            g.put_cluster(&mut t, 0, 0, &text, 1, D, NONE),
            PutOutcome::Written
        );
    }
    let usage = t.usage();
    assert!(usage.cluster_entries <= 8 && usage.cluster_bytes <= 4096);
    assert!(usage.cluster_degraded >= 1_990);
    assert_eq!(g.validate(&t), Ok(()));
}

#[test]
fn a_scroll_flood_does_not_grow_the_grid_or_wrap_a_counter() {
    let mut s = Screen::new(ScreenKey::Primary, Size { rows: 24, cols: 80 }).unwrap();
    let first = s.grid().footprint_bytes();
    let mut last_uid = 0;
    for _ in 0..100_000 {
        let _ = s.scroll_up(&tables(), Region::full(s.size()), 1, Fill::BLANK);
        let uid = s.grid().live_row(23).unwrap().uid.get();
        assert!(uid > last_uid, "uids never repeat");
        last_uid = uid;
    }
    assert!(
        s.grid().footprint_bytes() <= first + 130 * 80 * 8,
        "bounded by the pool cap"
    );
    assert!(s.pending_bytes() <= 1 << 20);
}

#[test]
fn a_style_held_by_a_cell_survives_a_degraded_intern_storm() {
    let mut set = ScreenSet::new(Size { rows: 3, cols: 6 }, TableBudgets::default(), 3).unwrap();
    let (screen, t) = set.split_active();
    let keep = t.intern_style(Style {
        fg: Color::Rgb(1, 2, 3),
        ..Style::default()
    });
    let _ = screen.grid_mut().put_ascii(0, 0, b"k", keep, NONE);
    for i in 0..70_000_u32 {
        let _ = t.intern_style(Style {
            fg: Color::Rgb((i & 255) as u8, (i >> 8) as u8, 9),
            ..Style::default()
        });
    }
    let _ = set.sweep();
    assert!(set.tables().is_style_live(keep));
    assert_eq!(
        set.get(ScreenKey::Primary).grid().validate(set.tables()),
        Ok(())
    );
}
