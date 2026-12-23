//! The row geometry of sealed history (`SealedRows`) against a brute-force wrap of the text:
//! lower bounds and monotone growth while counts arrive, equality once they are in.

mod history_support;
mod reader_support;
use history_support::brute_rows::Model;
use proptest::prelude::*;
use reader_support::*;
use tililix_engine::storage::{
    scan_block_calls, BlockCache, HistorySnapshot, LineCell, LineCellRel, LocateLimits, Pos,
    ReadError, SealedRows, WidthStep, DEFAULT_CACHE_BYTES,
};

const PIECES: [&str; 12] = [
    "a",
    "bc",
    " ",
    "~",
    "\u{e9}",
    "\u{436}",
    "e\u{301}",
    "\u{4e2d}",
    "\u{1f642}",
    "\u{1f469}\u{200d}\u{1f467}",
    "w",
    "xyz",
];

fn text_of(parts: &[usize], reps: usize) -> String {
    parts
        .iter()
        .map(|&p| PIECES[p % PIECES.len()].repeat(1 + reps % 9))
        .collect()
}

/// A history of `lines` sealed `seal` lines per block; `cap` keeps only that many lines.
fn build(lines: &[String], seal: usize, cap: Option<u64>) -> HistorySnapshot {
    let mut rig = Rig::new(4, 30).small_blocks(seal);
    if let Some(n) = cap {
        rig.s.set_history_budget(budget_lines(n));
    }
    for l in lines {
        rig.line(l);
    }
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
    rig.s.history()
}

fn step(snap: &HistorySnapshot, width: u16, bytes: usize) -> bool {
    let p = snap.advance_widths(
        width,
        WidthStep {
            max_scan_bytes: bytes,
        },
    );
    p.blocks_done == p.blocks_total
}

fn probes(m: &Model) -> Vec<Pos> {
    let mut v = Vec::new();
    for (i, l) in m.lines.iter().enumerate() {
        let line = id_at(m.first + i as u64);
        v.push(Pos { line, off: 0 });
        if l.cells > 1 {
            v.push(Pos {
                line,
                off: l.cells / 2,
            });
            v.push(Pos {
                line,
                off: l.cells - 1,
            });
        }
    }
    v
}

fn history() -> impl Strategy<Value = (Vec<String>, usize, Option<u64>)> {
    let line = (
        prop::collection::vec(0usize..12, 0..40),
        0usize..60,
        prop::bool::weighted(0.15),
    )
        .prop_map(|(parts, reps, long)| {
            if long {
                "m".repeat(200 + reps * 5)
            } else {
                text_of(&parts, reps)
            }
        });
    (
        prop::collection::vec(line, 0..40),
        1usize..9,
        prop::option::of(3u64..30),
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Catches: an estimate above the true count, a count that falls as the scan advances, a
    /// guess that moves backward with the row or leaves the sealed range, and a final answer
    /// that differs from wrapping the text.
    #[test]
    fn naive_rows_agree_with_the_brute_force_oracle(
        (lines, seal, cap) in history(),
        width in 1u16..=300,
        bytes in 1usize..4000,
    ) {
        let snap = build(&lines, seal, cap);
        let m = Model::from_snapshot(&snap);
        let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
        let (first, end) = (snap.first_line().get(), snap.sealed_end().get());
        let truth = m.total(width);
        let pos = probes(&m);
        let (mut last_total, mut last_rows) = (0_u64, vec![0_u64; pos.len()]);
        for _ in 0..100_000 {
            let t = snap.sealed_rows(width, &mut cache).unwrap();
            prop_assert!(t.rows <= truth, "estimate {} above {}", t.rows, truth);
            prop_assert!(t.rows >= last_total, "total fell");
            prop_assert!(!t.exact || t.rows == truth);
            last_total = t.rows;
            for (p, last) in pos.iter().zip(last_rows.iter_mut()) {
                let r = snap.row_of_pos(width, *p, &mut cache).unwrap();
                prop_assert!(r.rows <= m.row_of_pos(width, *p));
                prop_assert!(r.rows >= *last, "row of {:?} fell", p);
                prop_assert!(!r.exact || r.rows == m.row_of_pos(width, *p));
                *last = r.rows;
            }
            let mut prev: Option<Pos> = None;
            for row in (0..t.rows).step_by(1 + (t.rows / 25) as usize) {
                let g = snap.guess_pos_at_row(width, row, &mut cache).unwrap().expect("inside");
                prop_assert!(g.pos.line.get() >= first && g.pos.line.get() < end);
                prop_assert!(prev.is_none_or(|p| p <= g.pos), "guess moved backward");
                prop_assert!(!g.exact || Some(g.pos) == m.pos_at_row(width, row));
                prev = Some(g.pos);
            }
            prop_assert!(snap.guess_pos_at_row(width, t.rows, &mut cache).unwrap().is_none());
            if step(&snap, width, bytes) {
                break;
            }
        }
        let t = snap.sealed_rows(width, &mut cache).unwrap();
        prop_assert!(t.exact);
        prop_assert_eq!(t.rows, truth);
        for p in &pos {
            let r = snap.row_of_pos(width, *p, &mut cache).unwrap();
            prop_assert!(r.exact);
            prop_assert_eq!(r.rows, m.row_of_pos(width, *p));
        }
        for row in 0..truth.min(400) {
            let g = snap.guess_pos_at_row(width, row, &mut cache).unwrap().expect("inside");
            prop_assert!(g.exact);
            prop_assert_eq!(Some(g.pos), m.pos_at_row(width, row));
            prop_assert_eq!(g.row, row);
        }
        for (i, l) in m.lines.iter().enumerate() {
            let rows = snap.line_rows(width, id_at(m.first + i as u64), &mut cache).unwrap();
            prop_assert_eq!(u64::from(rows), l.rows(width));
        }
        // the exact-only methods keep their answers
        let old = snap.total_rows(width, &mut cache).unwrap();
        prop_assert!(old.exact);
        prop_assert_eq!(old.rows, truth);
        for p in pos.iter().step_by(3) {
            prop_assert_eq!(snap.row_of(width, *p, &mut cache).unwrap().row, m.row_of_pos(width, *p));
        }
    }
}

/// Catches: `line_rows` waiting for a scan or returning 0, and the range errors.
#[test]
fn line_rows_answers_before_any_scan_and_refuses_outside_the_sealed_range() {
    let mut rig = Rig::new(4, 30).small_blocks(4);
    for i in 0..20 {
        rig.line(&"x".repeat(5 + i * 13));
    }
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let first = snap.first_line().get();
    assert_eq!(snap.line_rows(10, id_at(first), &mut cache), Ok(1));
    assert_eq!(snap.line_rows(10, id_at(first + 3), &mut cache), Ok(5));
    let end = snap.sealed_end();
    assert!(matches!(
        snap.line_rows(10, end, &mut cache),
        Err(ReadError::NotSealed { .. })
    ));
    assert!(matches!(
        snap.row_of_pos(10, Pos { line: end, off: 0 }, &mut cache),
        Err(ReadError::NotSealed { .. })
    ));
    let span = snap
        .block_span(10, id_at(first))
        .unwrap()
        .expect("a whole block");
    assert_eq!((span.first, span.end), (id_at(first), id_at(first + 4)));
}

/// Catches: a `refine` that scans another block, ignores its budget, or skips the counter.
#[test]
fn refine_finishes_the_block_of_a_line_and_counts_the_scan() {
    let mut rig = Rig::new(4, 30).small_blocks(4);
    for i in 0..24 {
        rig.line(&"\u{4e2d}".repeat(40 + i));
    }
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let before = scan_block_calls();
    let target = id_at(snap.first_line().get() + 9);
    assert_eq!(snap.refine(7, target, &mut cache, 1 << 20), Ok(true));
    assert!(scan_block_calls() > before);
    let t = snap.sealed_rows(7, &mut cache).unwrap();
    assert!(!t.exact, "only one block was scanned");
    assert_eq!(
        snap.refine(7, target, &mut cache, 0),
        Ok(true),
        "already exact"
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    /// Catches: rows counted from the index instead of the line, and a continuation piece whose
    /// rows are not added to the pieces before it.
    #[test]
    fn locate_in_line_is_locate_minus_the_first_row_of_the_line(
        n in 3usize..30,
        len in 1usize..500,
        width in 1u16..120,
        cuts in prop::collection::vec(0usize..500, 1..8),
    ) {
        let mut rig = Rig::new(4, 30).small_blocks(3);
        for i in 0..n {
            rig.line(&"abcdefghij".repeat(1 + (i * len) / 10 % 50));
        }
        rig.lines(4, "t");
        rig.s.settle(&rig.t);
        let snap = rig.s.history();
        converge(&snap, width, 4096);
        let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
        let sealed = snap.sealed_end().get() - snap.first_line().get();
        prop_assume!(sealed > 0);
        let line = id_at(snap.first_line().get() + len as u64 % sealed);
        let cells = snap.line_cells(line).unwrap().unwrap() as usize;
        let mut offsets: Vec<usize> = cuts.iter().map(|c| c % (cells + 1)).collect();
        offsets.sort_unstable();
        let lim = LocateLimits { max_scan_bytes: 1 << 20 };
        let (mut abs, mut rel) = (Vec::new(), Vec::new());
        snap.locate(width, line, &offsets, &lim, &mut cache, &mut abs).unwrap();
        let got = snap.locate_in_line(width, line, &offsets, &lim, &mut cache, &mut rel).unwrap();
        prop_assert!(got.complete);
        let first_row = snap.rows_of_lines(width, line..line.saturating_add(1), &mut cache).unwrap().first_row;
        prop_assert_eq!(abs.len(), rel.len());
        for (a, r) in abs.iter().zip(&rel) {
            match (a, r) {
                (LineCell::At { row, col, clipped }, LineCellRel::At { row_in_line, col: c2, clipped: k2 }) => {
                    prop_assert_eq!(u64::from(*row_in_line), row - first_row);
                    prop_assert_eq!((col, clipped), (c2, k2));
                }
                _ => prop_assert!(false, "pruned"),
            }
        }
    }
}

/// Catches: `locate_in_line` reading the row index (it must work with no block counted).
#[test]
fn locate_in_line_needs_no_counts_and_marks_a_pruned_line() {
    let mut rig = Rig::new(4, 30).small_blocks(3);
    for i in 0..30 {
        rig.line(&"q".repeat(50 + i));
    }
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let lim = LocateLimits {
        max_scan_bytes: 1 << 20,
    };
    let line = id_at(snap.first_line().get() + 20);
    let mut out = Vec::new();
    snap.locate_in_line(10, line, &[0, 25, 49], &lim, &mut cache, &mut out)
        .unwrap();
    let rows: Vec<u32> = out
        .iter()
        .map(|c| match c {
            LineCellRel::At { row_in_line, .. } => *row_in_line,
            LineCellRel::Pruned => u32::MAX,
        })
        .collect();
    assert_eq!(rows, [0, 2, 4]);
}
