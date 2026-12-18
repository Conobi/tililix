//! Scroll, insert and delete lines, history, live line ids.

use tililix_engine::storage::{
    changed_since, Cell, CellAttrs, Color, Fill, LineId, Region, RowFlags, RowKey, Screen,
    ScreenKey, Size, Style, StyleId, TableBudgets, Tables, Wide,
};

const D: StyleId = StyleId::DEFAULT;
const NONE: CellAttrs = CellAttrs::NONE;

fn tables() -> Tables {
    Tables::new(TableBudgets::default(), 1)
}

fn screen(rows: u16, cols: u16) -> Screen {
    Screen::new(ScreenKey::Primary, Size { rows, cols }).expect("small screen")
}

/// Row `r` holds the text `r{r}`.
fn label(s: &mut Screen) {
    for r in 0..s.size().rows {
        let text = format!("r{r}");
        let _ = s.grid_mut().put_ascii(r, 0, text.as_bytes(), D, NONE);
    }
}

fn text(s: &Screen, r: u16) -> String {
    s.grid()
        .row_cells(r)
        .iter()
        .filter_map(Cell::scalar)
        .collect()
}

fn uids(s: &Screen) -> Vec<u64> {
    (0..s.size().rows)
        .map(|r| s.grid().live_row(r).expect("row").uid.get())
        .collect()
}

fn full(s: &Screen) -> Region {
    Region::full(s.size())
}

#[test]
fn scroll_one_line_stamps_one_row() {
    let mut s = screen(24, 80);
    label(&mut s);
    let seen = s.begin_capture();
    let before = uids(&s);
    s.grid_mut().reset_stats();
    let report = s.scroll_up(&tables(), full(&s), 1, Fill::BLANK);
    let stats = s.grid().stats();
    assert_eq!((stats.rows_stamped, stats.cells_copied), (1, 0));
    let newer = (0..24)
        .filter(|&r| changed_since(s.grid().live_row(r).unwrap().changed_at, seen))
        .count();
    assert_eq!(
        newer, 1,
        "only the fresh bottom row is newer than the capture"
    );
    assert_eq!(uids(&s)[..23], before[1..], "survivors keep their uid");
    assert!(!before.contains(&uids(&s)[23]));
    assert_eq!(text(&s, 0), "r1");
    assert_eq!(text(&s, 23), "");
    assert_eq!(report.into_history, 1);
    assert_eq!(report.delta, -1);
    assert_eq!(report.region, full(&s));
    assert!(
        !report.live_epoch_bumped,
        "a history scroll keeps the line ids valid"
    );
}

#[test]
fn rows_that_scroll_off_wait_in_the_pending_ring_in_order() {
    let mut s = screen(4, 6);
    label(&mut s);
    let report = s.scroll_up(&tables(), full(&s), 2, Fill::BLANK);
    assert_eq!(report.into_history, 2);
    assert_eq!(s.pending_len(), 2);
    let pending: Vec<String> = (0..2)
        .map(|i| {
            let row = s.pending_row(i).expect("pending row");
            row.cells.iter().filter_map(Cell::scalar).collect()
        })
        .collect();
    assert_eq!(pending, vec!["r0", "r1"]);
    assert_eq!(s.pending_row(2).map(|r| r.uid), None);
    assert_eq!(
        (text(&s, 0), text(&s, 1), text(&s, 2)),
        ("r2".into(), "r3".into(), String::new())
    );
    assert_eq!(s.departed(), &[0, 1]);
}

#[test]
fn only_a_full_width_top_anchored_scroll_up_on_the_primary_goes_to_history() {
    let region = |top, bottom, left, right| Region {
        top,
        bottom,
        left,
        right,
    };
    let cases: [(&str, ScreenKey, bool, Region); 5] = [
        (
            "top below zero",
            ScreenKey::Primary,
            true,
            region(1, 5, 0, 5),
        ),
        ("margins", ScreenKey::Primary, true, region(0, 5, 1, 5)),
        ("history off", ScreenKey::Primary, false, region(0, 5, 0, 5)),
        ("alternate", ScreenKey::Alternate, true, region(0, 5, 0, 5)),
        (
            "alternate even if asked",
            ScreenKey::Alternate,
            false,
            region(0, 5, 0, 5),
        ),
    ];
    for (name, key, history, r) in cases {
        let mut s = Screen::new(key, Size { rows: 6, cols: 6 }).unwrap();
        s.set_history(history);
        label(&mut s);
        let report = s.scroll_up(&tables(), r, 1, Fill::BLANK);
        assert_eq!((report.into_history, s.pending_len()), (0, 0), "{name}");
        assert!(
            report.live_epoch_bumped,
            "{name}: a discarding scroll renumbers"
        );
    }
    let mut s = screen(6, 6);
    assert!(s.history_enabled());
    let mut alt = Screen::new(ScreenKey::Alternate, Size { rows: 6, cols: 6 }).unwrap();
    assert!(!alt.history_enabled());
    alt.set_history(true);
    assert!(
        !alt.history_enabled(),
        "the alternate screen cannot enable history"
    );
    s.set_history(false);
    assert!(!s.history_enabled());
}

#[test]
fn scroll_down_discards_the_bottom_rows_and_bumps_the_epoch() {
    let mut s = screen(4, 6);
    label(&mut s);
    let before = uids(&s);
    let report = s.scroll_down(full(&s), 1, Fill::BLANK);
    assert_eq!(
        (report.into_history, report.delta, report.live_epoch_bumped),
        (0, 1, true)
    );
    assert_eq!(
        (text(&s, 0), text(&s, 1), text(&s, 3)),
        (String::new(), "r0".into(), "r2".into())
    );
    assert_eq!(uids(&s)[1..], before[..3]);
    assert_eq!(s.pending_len(), 0);
    assert_eq!(s.departed(), &[3]);
}

#[test]
fn a_region_scroll_moves_only_its_rows() {
    let mut s = screen(6, 6);
    label(&mut s);
    let r = Region {
        top: 1,
        bottom: 3,
        left: 0,
        right: 5,
    };
    let report = s.scroll_up(&tables(), r, 1, Fill::BLANK);
    assert_eq!(report.into_history, 0);
    let all: Vec<String> = (0..6).map(|i| text(&s, i)).collect();
    assert_eq!(all, vec!["r0", "r2", "r3", "", "r4", "r5"]);
}

#[test]
fn a_margin_scroll_copies_cells_and_never_touches_history() {
    let mut s = screen(4, 8);
    for r in 0..4_u16 {
        let line = vec![b'a' + u8::try_from(r).unwrap(); 8];
        let _ = s.grid_mut().put_ascii(r, 0, &line, D, NONE);
    }
    s.grid_mut()
        .set_row_flags(1, RowFlags::EMPTY.with_wrap(true));
    let before = uids(&s);
    s.grid_mut().reset_stats();
    let r = Region {
        top: 0,
        bottom: 2,
        left: 2,
        right: 4,
    };
    let report = s.scroll_up(&tables(), r, 1, Fill::BLANK);
    assert_eq!(report.into_history, 0);
    assert_eq!(uids(&s), before);
    assert_eq!(text(&s, 0), "aabbbaaa");
    assert_eq!(
        text(&s, 2),
        "ccccc",
        "the vacated band is blank, the cells outside it stay"
    );
    assert_eq!(s.grid().cell(2, 2).scalar(), None);
    assert!(
        s.grid().hint_flags(1).wrap(),
        "a band scroll keeps every row's flags"
    );
    assert_eq!(s.grid().stats().cells_copied, 6);
    assert_eq!(s.pending_len(), 0);
    assert_eq!(s.departed(), &[] as &[u16]);
}

#[test]
fn counts_are_clamped_and_empty_regions_do_nothing() {
    let mut s = screen(4, 6);
    label(&mut s);
    let noop = |r: Region| tililix_engine::storage::ScrollReport {
        into_history: 0,
        region: r,
        delta: 0,
        live_epoch_bumped: false,
    };
    let epoch = s.live_epoch();
    assert_eq!(
        s.scroll_up(&tables(), full(&s), 0, Fill::BLANK),
        noop(full(&s))
    );
    let bad = Region {
        top: 3,
        bottom: 1,
        left: 0,
        right: 5,
    };
    assert_eq!(s.scroll_up(&tables(), bad, 1, Fill::BLANK), noop(bad));
    let off = Region {
        top: 9,
        bottom: 12,
        left: 0,
        right: 5,
    };
    assert_eq!(s.scroll_down(off, 1, Fill::BLANK), noop(off));
    assert_eq!(s.live_epoch(), epoch);
    assert_eq!(text(&s, 0), "r0");
    let report = s.scroll_up(
        &tables(),
        Region {
            bottom: 99,
            right: 99,
            ..full(&s)
        },
        u16::MAX,
        Fill::BLANK,
    );
    assert_eq!(
        (report.into_history, report.delta, report.region),
        (4, -4, full(&s))
    );
    assert!((0..4).all(|r| text(&s, r).is_empty()));
}

#[test]
fn a_background_fill_makes_styled_rows_that_are_not_simple() {
    let mut s = screen(3, 5);
    let mut tables = Tables::new(TableBudgets::default(), 1);
    let bg = tables.intern_style(Style {
        bg: Color::Palette(4),
        ..Style::default()
    });
    let _ = s.scroll_up(&tables, full(&s), 1, Fill::background(bg));
    let row = s.grid().live_row(2).unwrap();
    assert!(row
        .cells
        .iter()
        .all(|c| c.style() == bg && c.scalar().is_none()));
    assert!(row.flags.styled() && !row.flags.simple());
    assert_eq!(s.grid().row_extent(2), 5);
}

#[test]
fn the_pending_ring_is_bounded_by_freezing() {
    let mut s = screen(4, 80);
    s.set_max_pending_bytes(4 * 80 * 8);
    for _ in 0..100 {
        let _ = s.scroll_up(&tables(), full(&s), 1, Fill::BLANK);
    }
    assert!(s.pending_len() <= 4);
    assert_eq!(s.grid().stats().pending_dropped, 0);
    assert_eq!(s.frozen().counters().rows + s.pending_len(), 100);
    assert!(s.pending_bytes() <= 4 * 80 * 8);
    let footprint = s.grid().footprint_bytes();
    for _ in 0..1000 {
        let _ = s.scroll_up(&tables(), full(&s), 1, Fill::BLANK);
    }
    assert_eq!(
        s.grid().footprint_bytes(),
        footprint,
        "no growth under a scroll flood"
    );
}

#[test]
fn a_row_wider_than_the_ring_still_passes_through_it() {
    let mut s = screen(2, 100);
    s.set_max_pending_bytes(8);
    let _ = s.scroll_up(&tables(), full(&s), 2, Fill::BLANK);
    assert_eq!(s.pending_len(), 0, "an oversized row freezes at once");
    assert_eq!(s.frozen().counters().rows, 2);
    assert_eq!(s.grid().stats().pending_dropped, 0);
}

#[test]
fn wide_pair_survives_a_scroll_whole() {
    let mut s = screen(3, 6);
    let _ = s.grid_mut().put(1, 2, '日', 2, D, NONE);
    let _ = s.scroll_up(&tables(), full(&s), 1, Fill::BLANK);
    assert_eq!(
        (s.grid().cell(0, 2).wide(), s.grid().cell(0, 3).wide()),
        (Wide::Wide, Wide::SpacerTail)
    );
}

fn chain(s: &mut Screen) {
    // row 2 wraps into row 3
    s.grid_mut()
        .set_row_flags(2, RowFlags::EMPTY.with_wrap(true));
    s.grid_mut()
        .set_row_flags(3, RowFlags::EMPTY.with_wrap_continuation(true));
}

#[test]
fn insert_lines_clears_the_chain_flags_of_moved_rows() {
    let mut s = screen(6, 4);
    label(&mut s);
    chain(&mut s);
    let report = s.insert_lines(1, 2, full(&s), Fill::BLANK);
    let all: Vec<String> = (0..6).map(|i| text(&s, i)).collect();
    assert_eq!(all, vec!["r0", "", "", "r1", "r2", "r3"]);
    assert_eq!(
        (report.into_history, report.delta, report.live_epoch_bumped),
        (0, 2, true)
    );
    assert_eq!(
        report.region,
        Region { top: 1, ..full(&s) },
        "the region reported starts at the cursor row"
    );
    for r in 0..6 {
        let f = s.grid().hint_flags(r);
        assert!(!f.wrap() && !f.wrap_continuation(), "row {r}");
    }
    assert_eq!(s.pending_len(), 0);
}

#[test]
fn delete_lines_never_goes_to_history_even_at_row_zero() {
    let mut s = screen(4, 4);
    label(&mut s);
    chain(&mut s);
    let report = s.delete_lines(0, 1, full(&s), Fill::BLANK);
    assert_eq!((report.into_history, report.delta), (0, -1));
    assert_eq!((text(&s, 0), text(&s, 3)), ("r1".into(), String::new()));
    assert_eq!(s.pending_len(), 0);
    assert!(
        !s.grid().hint_flags(1).wrap(),
        "the moved row lost its wrap flag"
    );
}

#[test]
fn su_and_sd_keep_the_flags_of_the_rows_they_move() {
    let mut s = screen(6, 4);
    label(&mut s);
    chain(&mut s);
    let _ = s.scroll_down(full(&s), 1, Fill::BLANK);
    assert!(s.grid().hint_flags(3).wrap() && s.grid().hint_flags(4).wrap_continuation());
    let _ = s.scroll_up(&tables(), Region { top: 1, ..full(&s) }, 1, Fill::BLANK);
    assert!(s.grid().hint_flags(2).wrap() && s.grid().hint_flags(3).wrap_continuation());
}

#[test]
fn insert_and_delete_lines_stay_inside_the_region_and_outside_it_do_nothing() {
    let mut s = screen(6, 4);
    label(&mut s);
    let region = Region {
        top: 1,
        bottom: 4,
        ..full(&s)
    };
    let _ = s.insert_lines(2, 1, region, Fill::BLANK);
    let all: Vec<String> = (0..6).map(|i| text(&s, i)).collect();
    assert_eq!(all, vec!["r0", "r1", "", "r2", "r3", "r5"]);
    let epoch = s.live_epoch();
    let report = s.delete_lines(5, 1, region, Fill::BLANK);
    assert_eq!(
        (report.into_history, report.delta, report.live_epoch_bumped),
        (0, 0, false)
    );
    let report = s.insert_lines(0, 1, region, Fill::BLANK);
    assert_eq!(report.delta, 0, "the cursor is above the region");
    assert_eq!(s.live_epoch(), epoch);
    let report = s.delete_lines(1, u16::MAX, region, Fill::BLANK);
    assert_eq!(
        report.delta, -4,
        "clamped to the rows from the cursor to the bottom margin"
    );
    assert_eq!(
        (text(&s, 0), text(&s, 1), text(&s, 5)),
        ("r0".into(), String::new(), "r5".into())
    );
}

#[test]
fn margin_insert_and_delete_copy_cells_and_keep_the_flags() {
    let mut s = screen(4, 8);
    label(&mut s);
    chain(&mut s);
    let region = Region {
        top: 0,
        bottom: 3,
        left: 1,
        right: 6,
    };
    let _ = s.insert_lines(1, 1, region, Fill::BLANK);
    assert!(s.grid().hint_flags(2).wrap() && s.grid().hint_flags(3).wrap_continuation());
    assert_eq!(s.grid().cell(0, 0).scalar(), Some('r'));
    assert_eq!(s.pending_len(), 0);
}

#[test]
fn clear_screen_into_history_moves_every_live_row_and_leaves_blank_simple_rows() {
    let mut s = screen(4, 6);
    label(&mut s);
    let line0 = s.first_live_line();
    let report = s.clear_screen_into_history(&tables());
    assert_eq!((report.into_history, report.delta), (4, -4));
    assert_eq!(s.pending_len(), 4);
    assert!((0..4).all(|r| text(&s, r).is_empty() && s.grid().hint_flags(r).simple()));
    assert_eq!(s.first_live_line(), line0.saturating_add(4));
}

#[test]
fn clear_screen_into_history_is_a_no_op_without_history() {
    for (key, history) in [(ScreenKey::Primary, false), (ScreenKey::Alternate, true)] {
        let mut s = Screen::new(key, Size { rows: 3, cols: 4 }).unwrap();
        s.set_history(history);
        label(&mut s);
        let report = s.clear_screen_into_history(&tables());
        assert_eq!(
            (report.into_history, report.delta, report.live_epoch_bumped),
            (0, 0, false)
        );
        assert_eq!(text(&s, 0), "r0", "nothing was cleared");
        assert_eq!(s.pending_len(), 0);
    }
}

fn keys(s: &Screen) -> Vec<(u64, u32)> {
    let mut out = Vec::new();
    s.live_keys(&mut out);
    out.iter()
        .map(|k| (k.line.get() - LineId::ORIGIN.get(), k.start))
        .collect()
}

/// Rows 0 and 1 wrap, row 2 ends the line: one logical line over three rows; rows 3.. are plain.
fn wrapped(s: &mut Screen) {
    let g = s.grid_mut();
    g.set_row_flags(0, RowFlags::EMPTY.with_wrap(true));
    g.set_row_flags(
        1,
        RowFlags::EMPTY.with_wrap(true).with_wrap_continuation(true),
    );
    g.set_row_flags(2, RowFlags::EMPTY.with_wrap_continuation(true));
}

#[test]
fn a_fresh_screen_numbers_its_rows_from_the_origin() {
    let s = screen(4, 5);
    assert_eq!(keys(&s), vec![(0, 0), (1, 0), (2, 0), (3, 0)]);
    assert_eq!(s.first_live_line(), LineId::ORIGIN);
}

#[test]
fn a_wrapped_line_counts_cells_across_its_rows() {
    let mut s = screen(5, 4);
    wrapped(&mut s);
    assert_eq!(keys(&s), vec![(0, 0), (0, 4), (0, 8), (1, 0), (2, 0)]);
}

#[test]
fn a_wrapped_line_keeps_counting_across_a_history_scroll() {
    let mut s = screen(5, 4);
    wrapped(&mut s);
    let epoch = s.live_epoch();
    let _ = s.scroll_up(&tables(), full(&s), 1, Fill::BLANK);
    assert_eq!(
        keys(&s),
        vec![(0, 4), (0, 8), (1, 0), (2, 0), (3, 0)],
        "row 0 left; its line goes on"
    );
    assert_eq!(s.live_epoch(), epoch, "ids did not move");
    let _ = s.scroll_up(&tables(), full(&s), 1, Fill::BLANK);
    assert_eq!(keys(&s), vec![(0, 8), (1, 0), (2, 0), (3, 0), (4, 0)]);
    let _ = s.scroll_up(&tables(), full(&s), 1, Fill::BLANK);
    assert_eq!(
        s.first_live_line().get() - LineId::ORIGIN.get(),
        1,
        "the hard row closed line 0"
    );
    assert_eq!(keys(&s), vec![(1, 0), (2, 0), (3, 0), (4, 0), (5, 0)]);
}

#[test]
fn a_spacer_head_does_not_count_as_a_cell_of_the_line() {
    let mut s = screen(3, 4);
    s.grid_mut().set_spacer_head(0);
    s.grid_mut()
        .set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
    assert_eq!(keys(&s), vec![(0, 0), (0, 3), (1, 0)]);
    let _ = s.scroll_up(&tables(), full(&s), 1, Fill::BLANK);
    s.grid_mut()
        .set_row_flags(0, RowFlags::EMPTY.with_wrap_continuation(true));
    assert_eq!(
        keys(&s)[0],
        (0, 3),
        "the prefix is 3 cells, the head is not text"
    );
}

#[test]
fn a_prefix_whose_continuation_flag_is_gone_is_a_closed_line() {
    let mut s = screen(4, 4);
    wrapped(&mut s);
    let _ = s.scroll_up(&tables(), full(&s), 1, Fill::BLANK);
    assert_eq!(keys(&s)[0], (0, 4));
    let epoch = s.live_epoch();
    s.grid_mut().erase_cells(0, 0..2, Fill::BLANK);
    assert!(s.live_epoch() > epoch, "the flag change renumbers");
    assert_eq!(keys(&s)[0], (1, 0), "row 0 now starts the next line");
    let _ = s.scroll_up(&tables(), full(&s), 1, Fill::BLANK);
    assert_eq!(
        s.first_live_line().get() - LineId::ORIGIN.get(),
        1,
        "the scroll wrote the correction back"
    );
}

#[test]
fn pos_of_cell_adds_the_column_to_the_row_offset() {
    let mut s = screen(5, 4);
    wrapped(&mut s);
    let _ = s.scroll_up(&tables(), full(&s), 1, Fill::BLANK);
    let pos = |row, col| {
        s.pos_of_cell(row, col)
            .map(|p| (p.line.get() - LineId::ORIGIN.get(), p.off))
    };
    assert_eq!(pos(0, 0), Some((0, 4)));
    assert_eq!(pos(1, 3), Some((0, 11)));
    assert_eq!(pos(2, 2), Some((1, 2)));
    assert_eq!(pos(5, 0), None);
    assert_eq!(pos(0, 4), None);
}

#[test]
fn live_keys_reuses_the_callers_vector_and_sizes_it_to_the_rows() {
    let s = screen(7, 3);
    let mut out = vec![
        RowKey {
            line: LineId::ORIGIN,
            start: 9
        };
        50
    ];
    s.live_keys(&mut out);
    assert_eq!(out.len(), 7);
}

#[test]
fn a_flood_of_scrolls_numbers_lines_without_overflow() {
    let mut s = screen(3, 3);
    for _ in 0..10_000 {
        let _ = s.scroll_up(&tables(), full(&s), 3, Fill::BLANK);
    }
    assert_eq!(s.first_live_line().get() - LineId::ORIGIN.get(), 30_000);
    assert_eq!(keys(&s)[0], (30_000, 0));
}
