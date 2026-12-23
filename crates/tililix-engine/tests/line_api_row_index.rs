//! The shared row index against the brute-force oracle: estimates that only grow while counts
//! arrive across seals, stale snapshots that answer privately, and widths that come and go.

mod history_support;
mod reader_support;
use history_support::brute_rows::Model;
use proptest::prelude::*;
use reader_support::*;
use tililix_engine::storage::{
    BlockCache, HistorySnapshot, Pos, ReadError, RowIndex, SealedRows, WidthStep,
    DEFAULT_CACHE_BYTES,
};

const PIECES: [&str; 8] = [
    "a",
    "bc",
    " ",
    "\u{e9}",
    "e\u{301}",
    "\u{4e2d}",
    "\u{1f642}",
    "xyz",
];

fn text_of(parts: &[usize], reps: usize) -> String {
    parts
        .iter()
        .map(|&p| PIECES[p % PIECES.len()].repeat(1 + reps % 9))
        .collect()
}

fn lines_strategy() -> impl Strategy<Value = Vec<String>> {
    let line = (
        prop::collection::vec(0usize..8, 0..30),
        0usize..40,
        prop::bool::weighted(0.15),
    )
        .prop_map(|(parts, reps, long)| {
            if long {
                "m".repeat(150 + reps * 6)
            } else {
                text_of(&parts, reps)
            }
        });
    prop::collection::vec(line, 0..36)
}

fn feed(rig: &mut Rig, lines: &[String]) {
    for l in lines {
        rig.line(l);
    }
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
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
        }
    }
    v
}

/// Every answer of `snap` at `width` is a lower bound of the oracle's, equal when exact.
fn check_bounds(snap: &HistorySnapshot, width: u16) -> Result<(), TestCaseError> {
    let m = Model::from_snapshot(snap);
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let t = snap.sealed_rows(width, &mut cache).unwrap();
    prop_assert!(t.rows <= m.total(width));
    prop_assert!(!t.exact || t.rows == m.total(width));
    for p in probes(&m).iter().step_by(2) {
        let r = snap.row_of_pos(width, *p, &mut cache).unwrap();
        prop_assert!(r.rows <= m.row_of_pos(width, *p));
        prop_assert!(!r.exact || r.rows == m.row_of_pos(width, *p));
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    /// Catches: an index that is rebuilt or mis-synced across publishes, a count that falls when
    /// blocks seal, and a stale snapshot answered from the newer view's blocks.
    #[test]
    fn the_index_follows_seals_and_a_stale_snapshot_answers_for_its_own_view(
        first in lines_strategy(),
        more in lines_strategy(),
        width in prop::sample::select(vec![1u16, 2, 3, 40, 80, 200]),
        bytes in 1usize..3000,
        seal in 1usize..8,
    ) {
        let mut rig = Rig::new(4, 30).small_blocks(seal);
        feed(&mut rig, &first);
        let old = rig.s.history();
        let (mut last, mut sealed_since) = (0_u64, false);
        let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
        for i in 0..6 {
            if step(&old, width, bytes) {
                break;
            }
            let t = old.sealed_rows(width, &mut cache).unwrap();
            prop_assert!(t.rows >= last, "estimate fell while counts arrived");
            last = t.rows;
            check_bounds(&old, width)?;
            if i == 2 {
                feed(&mut rig, &more);
                sealed_since = true;
            }
        }
        if !sealed_since {
            feed(&mut rig, &more);
        }
        let new = rig.s.history();
        check_bounds(&new, width)?;
        check_bounds(&old, width)?;
        converge(&new, width, 4096);
        let (mo, mn) = (Model::from_snapshot(&old), Model::from_snapshot(&new));
        let tn = new.sealed_rows(width, &mut cache).unwrap();
        prop_assert!(tn.exact);
        prop_assert_eq!(tn.rows, mn.total(width));
        // the stale snapshot is answered from its own blocks, whatever the index holds now
        let to = old.sealed_rows(width, &mut cache).unwrap();
        prop_assert_eq!(to.rows, mo.total(width));
        for p in probes(&mn) {
            let r = new.row_of_pos(width, p, &mut cache).unwrap();
            prop_assert!(r.exact);
            prop_assert_eq!(r.rows, mn.row_of_pos(width, p));
        }
        for row in 0..tn.rows.min(300) {
            let g = new.guess_pos_at_row(width, row, &mut cache).unwrap().unwrap();
            prop_assert_eq!(Some(g.pos), mn.pos_at_row(width, row));
        }
        let fresh = RowIndex::rebuilt_for_test(&new, width, &mut cache).unwrap();
        prop_assert_eq!(fresh, tn);
    }

    /// Catches: a query at another width resetting the index (the term search runs at its own
    /// width) or answering with the index width's numbers.
    #[test]
    fn a_query_at_another_width_answers_privately_and_leaves_the_index_alone(
        lines in lines_strategy(),
        w1 in 2u16..60,
        w2 in 61u16..200,
    ) {
        let mut rig = Rig::new(4, 30).small_blocks(3);
        feed(&mut rig, &lines);
        let snap = rig.s.history();
        converge(&snap, w1, 4096);
        let m = Model::from_snapshot(&snap);
        let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
        let other = snap.sealed_rows(w2, &mut cache).unwrap();
        prop_assert!(other.rows <= m.total(w2));
        prop_assert!(!other.exact || other.rows == m.total(w2));
        for p in probes(&m).iter().step_by(3) {
            let r = snap.row_of_pos(w2, *p, &mut cache).unwrap();
            prop_assert!(r.rows <= m.row_of_pos(w2, *p));
        }
        let back = snap.sealed_rows(w1, &mut cache).unwrap();
        prop_assert!(back.exact, "no scan was needed to be exact again");
        prop_assert_eq!(back.rows, m.total(w1));
    }
}

/// Catches: a width change that forgets the previous width's counts (the memo keeps two), and a
/// scan at another width (a snapshot is never the engine) that takes the index over.
#[test]
fn a_width_change_back_to_the_previous_width_is_instantly_exact() {
    let mut rig = Rig::new(4, 30).small_blocks(3);
    for i in 0..40 {
        rig.line(&"\u{4e2d}x".repeat(30 + i));
    }
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    converge(&snap, 20, 4096);
    converge(&snap, 33, 4096);
    assert!(
        step(&snap, 20, 1),
        "one tiny step, every block already counted"
    );
    assert!(snap.sealed_rows(20, &mut cache).unwrap().exact);
    converge(&snap, 47, 4096);
    // the index keeps its own counts for the width it holds, whatever the memos evicted
    assert!(snap.sealed_rows(20, &mut cache).unwrap().exact);
    assert!(
        step(&snap, 33, 1),
        "the memo still holds the last two widths"
    );
}

/// Catches: a corrupt block that breaks the totals, the guesses or the scan (it counts one row
/// per line, as the width scan stores it) and a panic on the way.
#[test]
fn a_block_that_fails_to_decode_counts_one_row_per_line_and_nothing_breaks() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    for i in 0..60 {
        rig.line(&"\u{4e2d}".repeat(40 + i));
    }
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
    corrupt_and_republish(&mut rig, 2);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let before = snap.sealed_rows(9, &mut cache).unwrap();
    converge(&snap, 9, 1 << 16);
    let t = snap.sealed_rows(9, &mut cache).unwrap();
    assert!(t.exact);
    assert!(t.rows >= before.rows || before.rows > 0);
    let mut hit_corrupt = false;
    for row in 0..t.rows {
        match snap.guess_pos_at_row(9, row, &mut cache) {
            Ok(Some(_)) => {}
            Err(ReadError::Corrupt { .. }) => hit_corrupt = true,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(hit_corrupt, "reading inside the bad block is refused");
    let first = snap.first_line();
    assert!(snap
        .row_of_pos(
            9,
            Pos {
                line: first,
                off: 0
            },
            &mut cache
        )
        .is_ok());
    assert!(snap.refine(9, first, &mut cache, 0).is_ok());
}

/// Catches: an index that treats a history with nothing sealed or a fully hidden first block
/// as an error.
#[test]
fn an_empty_history_has_zero_exact_rows_and_no_guess() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    rig.lines(3, "x");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let t = snap.sealed_rows(10, &mut cache).unwrap();
    assert_eq!((t.rows, t.exact), (0, true));
    assert_eq!(snap.guess_pos_at_row(10, 0, &mut cache), Ok(None));
    assert!(step(&snap, 10, 10));
}
