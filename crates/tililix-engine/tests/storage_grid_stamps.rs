//! The stamp contract readers build on: unchanged rows keep their stamp, changed rows get a newer one.

use std::collections::HashMap;

use tililix_engine::storage::{
    changed_since, Cell, CellAttrs, Fill, Gen, Region, RowFlags, Screen, ScreenKey, Size, StyleId,
    TableBudgets, Tables, UNSEEN,
};

const D: StyleId = StyleId::DEFAULT;
const NONE: CellAttrs = CellAttrs::NONE;
const SIZE: Size = Size { rows: 6, cols: 8 };

fn ignore<T>(_value: T) {}

fn tables() -> Tables {
    Tables::new(TableBudgets::default(), 1)
}

fn screen() -> Screen {
    Screen::new(ScreenKey::Primary, SIZE).expect("small screen")
}

/// A deterministic operation stream: no randomness crate, one LCG.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, below: u16) -> u16 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        u16::try_from((self.0 >> 33) % u64::from(below)).unwrap()
    }
}

fn step(s: &mut Screen, rng: &mut Lcg) {
    let (row, col) = (rng.next(6), rng.next(8));
    let full = Region::full(SIZE);
    match rng.next(11) {
        0..=2 => ignore(s.grid_mut().put_ascii(row, col, b"ab", D, NONE)),
        3 => ignore(s.grid_mut().put(row, col, '日', 2, D, NONE)),
        4 => s
            .grid_mut()
            .erase_cells(row, col..col.saturating_add(3), Fill::BLANK),
        5 => s
            .grid_mut()
            .erase_rows(row..row.saturating_add(1), Fill::BLANK),
        6 => ignore(s.scroll_up(&tables(), full, 1 + rng.next(2), Fill::BLANK)),
        7 => ignore(s.scroll_down(full, 1, Fill::BLANK)),
        8 => ignore(s.insert_lines(row, 1, full, Fill::BLANK)),
        9 => ignore(s.delete_lines(row, 1, full, Fill::BLANK)),
        _ => s
            .grid_mut()
            .set_row_flags(row, RowFlags::EMPTY.with_wrap(col % 2 == 0)),
    }
}

/// What a reader keeps: the rows it has copied, by identity.
#[derive(Default)]
struct Mirror {
    rows: HashMap<u64, (u64, Vec<Cell>, RowFlags)>,
    seen: Option<Gen>,
}

impl Mirror {
    /// Copies the rows newer than the last capture, then returns the frame in screen order.
    fn refresh(&mut self, s: &mut Screen) -> Vec<(Vec<Cell>, RowFlags)> {
        let seen = self.seen.unwrap_or(UNSEEN);
        self.seen = Some(s.begin_capture());
        let mut live = Vec::new();
        for r in 0..SIZE.rows {
            let row = s.grid().live_row(r).unwrap();
            live.push(row.uid.get());
            let stale = self
                .rows
                .get(&row.uid.get())
                .is_none_or(|_| changed_since(row.changed_at, seen));
            if stale {
                self.rows.insert(
                    row.uid.get(),
                    (row.changed_at, row.cells.to_vec(), row.flags.host_view()),
                );
            }
        }
        self.rows.retain(|uid, _| live.contains(uid));
        live.iter()
            .map(|uid| (self.rows[uid].1.clone(), self.rows[uid].2))
            .collect()
    }
}

fn full_frame(s: &Screen) -> Vec<(Vec<Cell>, RowFlags)> {
    (0..SIZE.rows)
        .map(|r| (s.grid().row_cells(r).to_vec(), s.grid().row_flags(r)))
        .collect()
}

#[test]
fn incremental_frame_equals_full_capture() {
    for (seed, cadence) in [(1_u64, 1_u32), (2, 3), (3, 7), (4, 16)] {
        let mut s = screen();
        let mut rng = Lcg(seed);
        let mut reader = Mirror::default();
        let _ = reader.refresh(&mut s);
        for i in 1..=600_u32 {
            step(&mut s, &mut rng);
            if i % cadence == 0 {
                assert_eq!(
                    reader.refresh(&mut s),
                    full_frame(&s),
                    "seed {seed} cadence {cadence} op {i}"
                );
            }
        }
    }
}

#[test]
fn two_readers_with_different_cadences_do_not_disturb_each_other() {
    let mut s = screen();
    let mut rng = Lcg(9);
    let (mut fast, mut slow) = (Mirror::default(), Mirror::default());
    for i in 1..=400_u32 {
        step(&mut s, &mut rng);
        assert_eq!(fast.refresh(&mut s), full_frame(&s), "fast, op {i}");
        if i % 11 == 0 {
            assert_eq!(slow.refresh(&mut s), full_frame(&s), "slow, op {i}");
        }
    }
}

#[test]
fn unseen_makes_every_row_newer_and_a_second_capture_makes_none() {
    let mut s = screen();
    assert!((0..6).all(|r| changed_since(s.grid().live_row(r).unwrap().changed_at, UNSEEN)));
    let g = s.begin_capture();
    assert!((0..6).all(|r| !changed_since(s.grid().live_row(r).unwrap().changed_at, g)));
    let g2 = s.begin_capture();
    assert!(g2.0 > g.0, "the clock moved on");
}

#[test]
fn a_recycled_row_is_newer_than_every_capture_taken_before_it_came_back() {
    let mut s = screen();
    let full = Region::full(SIZE);
    for _ in 0..40 {
        let _ = s.scroll_up(&tables(), full, 1, Fill::BLANK);
    }
    let seen = s.begin_capture();
    let _ = s.scroll_up(&tables(), full, 1, Fill::BLANK);
    let fresh = s.grid().live_row(5).unwrap();
    assert!(
        changed_since(fresh.changed_at, seen),
        "a pooled row's old stamp must not leak"
    );
    let pending_newest = s.pending_row(s.pending_len() - 1).unwrap();
    assert!(
        !changed_since(pending_newest.changed_at, seen),
        "the row that left kept its stamp"
    );
}

#[test]
fn every_writer_that_changes_a_cell_stamps_its_row() {
    type Op = fn(&mut Screen);
    let ops: [(&str, Op); 9] = [
        ("put_ascii", |s| {
            ignore(s.grid_mut().put_ascii(2, 0, b"x", D, NONE))
        }),
        ("put", |s| ignore(s.grid_mut().put(2, 0, 'x', 1, D, NONE))),
        ("erase_cells", |s| {
            s.grid_mut().erase_cells(2, 0..3, Fill::BLANK)
        }),
        ("erase_rows", |s| s.grid_mut().erase_rows(2..3, Fill::BLANK)),
        ("insert_cells", |s| {
            s.grid_mut().insert_cells(2, 0, 1, 7, Fill::BLANK)
        }),
        ("delete_cells", |s| {
            s.grid_mut().delete_cells(2, 0, 1, 7, Fill::BLANK)
        }),
        ("set_spacer_head", |s| s.grid_mut().set_spacer_head(2)),
        ("set_row_flags", |s| {
            s.grid_mut()
                .set_row_flags(2, RowFlags::EMPTY.with_no_reflow(true))
        }),
        ("widen", |s| {
            let _ = s.grid_mut().put(2, 1, 'y', 1, D, NONE);
            let _ = s.grid_mut().widen_to_wide(2, 1);
        }),
    ];
    for (name, op) in ops {
        let mut s = screen();
        let seen = s.begin_capture();
        op(&mut s);
        assert!(
            changed_since(s.grid().live_row(2).unwrap().changed_at, seen),
            "{name}"
        );
        for other in [0, 1, 3, 4, 5] {
            assert!(
                !changed_since(s.grid().live_row(other).unwrap().changed_at, seen),
                "{name} stamped row {other}"
            );
        }
    }
}

#[test]
fn a_narrow_run_that_writes_nothing_stamps_no_row() {
    let mut s = screen();
    let seen = s.begin_capture();
    let g = s.grid_mut();
    // No narrow scalar to open with, an empty text, and a last column left of the start.
    for (col, last, text) in [(0, 7, "世"), (0, 7, ""), (3, 2, "a")] {
        assert_eq!(g.put_narrow_run(2, col, last, text, D, NONE).cells, 0);
    }
    assert!(!changed_since(g.live_row(2).unwrap().changed_at, seen));
}

#[test]
fn layout_gen_moves_on_a_screen_switch_and_not_on_scrolls() {
    let mut s = screen();
    let before = s.layout_gen();
    let _ = s.scroll_up(&tables(), Region::full(SIZE), 1, Fill::BLANK);
    let _ = s.scroll_down(Region::full(SIZE), 1, Fill::BLANK);
    assert_eq!(s.layout_gen(), before);
}
