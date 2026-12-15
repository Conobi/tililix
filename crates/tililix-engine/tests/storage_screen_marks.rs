//! The screen set, the mark phase and the sweep it drives.

use tililix_engine::storage::{
    CellAttrs, Color, Fill, Grid, Region, ScreenKey, ScreenSet, Size, SkipReason, Style,
    StyleBudget, StyleId, SweepOutcome, TableBudgets,
};

const D: StyleId = StyleId::DEFAULT;
const NONE: CellAttrs = CellAttrs::NONE;
const SIZE: Size = Size { rows: 4, cols: 10 };

fn set(max_ids: u32) -> ScreenSet {
    let budgets = TableBudgets {
        styles: StyleBudget { max_ids },
        ..TableBudgets::default()
    };
    ScreenSet::new(SIZE, budgets, 11).expect("small set")
}

fn bg(n: u8) -> Style {
    Style {
        bg: Color::Palette(n),
        ..Style::default()
    }
}

/// Fills the style table (default + 4 ids), then asks for a sweep with a degraded intern.
fn fill_table(set: &mut ScreenSet) -> [StyleId; 4] {
    let t = set.tables_mut();
    let ids = [
        t.intern_style(bg(1)),
        t.intern_style(bg(2)),
        t.intern_style(bg(3)),
        t.intern_style(bg(4)),
    ];
    let _ = t.intern_style(bg(5));
    assert!(t.sweep_due());
    ids
}

#[test]
fn a_new_set_starts_on_the_primary_and_switching_bumps_the_entered_layout() {
    let mut s = set(5);
    assert_eq!(s.active_key(), ScreenKey::Primary);
    assert!(s.get(ScreenKey::Primary).history_enabled());
    assert!(!s.get(ScreenKey::Alternate).history_enabled());
    let before = s.get(ScreenKey::Alternate).layout_gen();
    s.switch_to(ScreenKey::Alternate);
    assert_eq!(s.active_key(), ScreenKey::Alternate);
    assert_eq!(s.get(ScreenKey::Alternate).layout_gen(), before + 1);
    assert_eq!(s.get(ScreenKey::Primary).layout_gen(), 0);
    s.switch_to(ScreenKey::Alternate);
    assert_eq!(
        s.get(ScreenKey::Alternate).layout_gen(),
        before + 1,
        "switching to the active screen is free"
    );
    assert!(ScreenSet::new(
        Size {
            rows: u16::MAX,
            cols: u16::MAX
        },
        TableBudgets::default(),
        1
    )
    .is_err());
}

#[test]
fn screen_set_split_active_borrows_disjointly() {
    let mut s = set(5);
    {
        let (screen, tables) = s.split_active();
        let id = tables.intern_style(bg(9));
        let _ = screen.grid_mut().put_ascii(0, 0, b"hi", id, NONE);
        let fill = Fill::background(id);
        screen.grid_mut().erase_cells(0, 5..7, fill);
        let _ = Grid::cluster(tables, &screen.grid().cell(0, 0));
    }
    s.switch_to(ScreenKey::Alternate);
    let (screen, _) = s.split_active();
    assert_eq!(screen.key(), ScreenKey::Alternate);
}

#[test]
fn a_sweep_keeps_every_id_a_live_or_pending_row_reaches() {
    let mut s = set(6);
    let t = s.tables_mut();
    let ids = [
        t.intern_style(bg(1)),
        t.intern_style(bg(2)),
        t.intern_style(bg(3)),
        t.intern_style(bg(4)),
        t.intern_style(bg(5)),
    ];
    let _ = t.intern_style(bg(6));
    assert!(s.tables().sweep_due());
    let [simple_live, cell_alt, tail_alt, in_pending, unused] = ids;

    // 1. a SIMPLE row on the primary: only its text style is a root
    let _ = s
        .get_mut(ScreenKey::Primary)
        .grid_mut()
        .put_ascii(1, 0, b"abc", simple_live, NONE);
    // 2. a non-simple row on the alternate: a style on one cell, another only in the extent's tail
    let alt = s.get_mut(ScreenKey::Alternate).grid_mut();
    let _ = alt.put(0, 0, '日', 2, cell_alt, NONE);
    alt.erase_cells(0, 9..10, Fill::background(tail_alt));
    // 3. a row that scrolled into the pending ring
    let (primary, tables) = s.split_active();
    let _ = primary.grid_mut().put_ascii(0, 0, b"old", in_pending, NONE);
    let _ = primary.scroll_up(&*tables, Region::full(SIZE), 1, Fill::BLANK);
    assert_eq!(primary.pending_len(), 1);

    let outcome = s.sweep();
    let SweepOutcome::Swept(report) = outcome else {
        panic!("the sweep was due: {outcome:?}");
    };
    assert_eq!(report.styles_freed, 1, "only the style nothing reaches");
    for (name, id) in [
        ("simple", simple_live),
        ("cell", cell_alt),
        ("tail", tail_alt),
        ("pending", in_pending),
    ] {
        assert!(s.tables().is_style_live(id), "{name} row's style was swept");
    }
    assert!(!s.tables().is_style_live(unused));
}

#[test]
fn clusters_are_roots_and_an_unreferenced_cluster_is_freed() {
    let mut s = set(5);
    let _ = fill_table(&mut s);
    let (screen, tables) = s.split_active();
    let kept = "e\u{301}";
    let _ = screen
        .grid_mut()
        .put_cluster(tables, 2, 0, kept, 1, D, NONE);
    let _ = tables.intern_cluster("o\u{308}").expect("room");
    let SweepOutcome::Swept(report) = s.sweep() else {
        panic!("due")
    };
    assert_eq!(report.clusters_freed, 1, "the cluster no cell holds");
    let cell = s.get(ScreenKey::Primary).grid().cell(2, 0);
    assert_eq!(Grid::cluster(s.tables(), &cell), kept);
    assert_eq!(
        s.get(ScreenKey::Primary).grid().validate(s.tables()),
        Ok(())
    );
}

#[test]
fn marks_taken_before_an_intern_are_refused() {
    let mut s = set(5);
    let _ = fill_table(&mut s);
    let marks = s.marks();
    let _ = s.tables_mut().intern_cluster("e\u{301}").expect("room");
    assert_eq!(
        s.sweep_with(&marks),
        SweepOutcome::Skipped(SkipReason::StaleMarks)
    );
    assert_eq!(s.tables().usage().stale_marks, 1);
    let fresh = s.marks();
    assert!(
        matches!(s.sweep_with(&fresh), SweepOutcome::Swept(_)),
        "retaking the marks fixes it"
    );
}

#[test]
fn the_driver_never_marks_when_no_sweep_is_due() {
    let mut s = set(5);
    assert_eq!(s.sweep(), SweepOutcome::Skipped(SkipReason::NotRequested));
    let stale_before = s.tables().usage().stale_marks;
    let _ = s.tables_mut().intern_style(bg(1));
    assert_eq!(s.sweep(), SweepOutcome::Skipped(SkipReason::NotRequested));
    assert_eq!(
        s.tables().usage().stale_marks,
        stale_before,
        "the driver's marks are always fresh"
    );
}

#[test]
fn fill_held_across_clear_screen_into_history_survives() {
    let mut s = set(5);
    let [held, in_pending, clustered, orphan] = fill_table(&mut s);
    let kept = "e\u{301}";
    let _ = s.tables_mut().intern_cluster("o\u{308}").expect("room");

    // Two rows reach the pending ring only through the clear: a styled run and a cluster.
    let (screen, tables) = s.split_active();
    let _ = screen.grid_mut().put_ascii(0, 0, b"old", in_pending, NONE);
    let _ = screen
        .grid_mut()
        .put_cluster(tables, 1, 2, kept, 1, clustered, NONE);
    let fill = Fill::background(held);
    let (primary, tables) = s.split_active();
    let report = primary.clear_screen_into_history(&*tables);
    assert_eq!(report.into_history, 4);
    assert_eq!(s.get(ScreenKey::Primary).pending_len(), 4);

    // The held fill lands on the live rows only after the clear, as a printer's next erase would.
    s.get_mut(ScreenKey::Primary)
        .grid_mut()
        .erase_rows(0..4, fill);

    let SweepOutcome::Swept(swept) = s.sweep() else {
        panic!("the table was full, a sweep was due");
    };
    assert_eq!(swept.styles_freed, 1, "only the style nothing reaches");
    assert_eq!(swept.clusters_freed, 1, "only the cluster nothing holds");
    assert!(
        s.tables().is_style_live(held),
        "the live rows hold the fill"
    );
    assert!(
        s.tables().is_style_live(in_pending),
        "a pending row's style"
    );
    assert!(
        s.tables().is_style_live(clustered),
        "a pending cluster cell's style"
    );
    assert!(!s.tables().is_style_live(orphan), "nothing reaches it");
    let screen = s.get(ScreenKey::Primary);
    assert_eq!(screen.grid().validate(s.tables()), Ok(()));
    assert!(screen.pending_row(1).is_some());

    // The held id is still usable after the sweep.
    let (screen, tables) = s.split_active();
    let _ = screen.grid_mut().put_ascii(0, 0, b"ok", held, NONE);
    assert_eq!(screen.grid().validate(tables), Ok(()));
}

/// Interns one style per `bg(1..=n)`, then one more to degrade, so a sweep is due.
fn ids_then_due(set: &mut ScreenSet, n: u8) -> Vec<StyleId> {
    let t = set.tables_mut();
    let ids = (1..=n).map(|i| t.intern_style(bg(i))).collect();
    let _ = t.intern_style(bg(n + 1));
    assert!(t.sweep_due());
    ids
}

#[test]
fn a_sweep_after_cell_shifts_band_copies_and_line_shifts_keeps_what_is_visible() {
    let mut s = set(10);
    let ids = ids_then_due(&mut s, 9);
    let [a, b, c, d, e, f, g, h, i] = ids[..] else {
        panic!("nine ids")
    };
    let kept = "e\u{301}";
    let lost = "o\u{308}";
    {
        let (screen, tables) = s.split_active();
        let grid = screen.grid_mut();
        // row 0: x(a) cluster(b) y(c)
        let _ = grid.put(0, 0, 'x', 1, a, NONE);
        let _ = grid.put_cluster(tables, 0, 1, kept, 1, b, NONE);
        let _ = grid.put(0, 2, 'y', 1, c, NONE);
        // row 1: q(e) and p(d) against the right margin
        let _ = grid.put(1, 8, 'q', 1, e, NONE);
        let _ = grid.put(1, 9, 'p', 1, d, NONE);
        // row 2: r(g) inside the band
        let _ = grid.put(2, 1, 'r', 1, g, NONE);
        // row 3: s(h) inside the band, a cluster and z(i) outside it
        let _ = grid.put(3, 2, 's', 1, h, NONE);
        let _ = grid.put_cluster(tables, 3, 5, lost, 1, i, NONE);
        let _ = grid.put(3, 7, 'z', 1, i, NONE);

        // ICH then DCH on row 0: the fill `f` stays, the deleted `x(a)` goes.
        grid.insert_cells(0, 0, 1, 9, Fill::background(f));
        grid.delete_cells(0, 1, 1, 9, Fill::BLANK);
        // ICH by two pushes `q(e)` and `p(d)` off the margin.
        grid.insert_cells(1, 0, 2, 9, Fill::BLANK);
    }
    // A margin band copy: row 3's columns 0..=4 move to row 2, `r(g)` is overwritten.
    let band = Region {
        top: 2,
        bottom: 3,
        left: 0,
        right: 4,
    };
    let (screen, tables) = s.split_active();
    let _ = screen.scroll_up(&*tables, band, 1, Fill::BLANK);
    // IL at row 2 pushes the last row, with `z(i)` and the cluster, off the screen.
    let _ = screen.insert_lines(2, 1, Region::full(SIZE), Fill::BLANK);
    assert_eq!(screen.pending_len(), 0, "none of it went to history");
    let screen = s.get(ScreenKey::Primary);
    assert_eq!(
        screen.grid().validate(s.tables()),
        Ok(()),
        "the shifts leave a valid grid"
    );

    let SweepOutcome::Swept(report) = s.sweep() else {
        panic!("the table was full, a sweep was due");
    };
    for (name, id) in [("fill", f), ("cluster", b), ("y", c), ("s", h)] {
        assert!(s.tables().is_style_live(id), "{name} is still visible");
    }
    for (name, id) in [("x", a), ("p", d), ("q", e), ("r", g), ("z", i)] {
        assert!(!s.tables().is_style_live(id), "{name} was shifted off");
    }
    assert_eq!(report.styles_freed, 5);
    assert_eq!(
        report.clusters_freed, 1,
        "the cluster shifted off the screen"
    );
    let screen = s.get(ScreenKey::Primary);
    assert_eq!(Grid::cluster(s.tables(), &screen.grid().cell(0, 1)), kept);
    assert_eq!(screen.grid().validate(s.tables()), Ok(()));
}

#[test]
fn usage_reports_both_grids_the_pending_rows_and_the_tables() {
    let mut s = set(5);
    let usage = s.usage();
    let row = u64::from(SIZE.cols) * 8;
    let expect_grid = |spare: u64| (u64::from(SIZE.rows) + spare) * row;
    assert!(usage.live_grid_bytes[0] >= expect_grid(0));
    assert!(usage.live_grid_bytes[1] >= expect_grid(0));
    assert_eq!((usage.pending_rows, usage.pending_bytes), (0, 0));
    let (primary, tables) = s.split_active();
    let _ = primary.scroll_up(&*tables, Region::full(SIZE), 2, Fill::BLANK);
    let usage = s.usage();
    assert_eq!((usage.pending_rows, usage.pending_bytes), (2, 2 * row));
    assert_eq!(usage.style_entries, 1, "the default style");
    assert_eq!(s.stats().rows_stamped, 2);
}
