//! The row index through every history event: seal, compression, prune by lines and by bytes,
//! retreat, clear and a width change, each checked against an index built from scratch and
//! against the brute-force oracle.

mod history_support;
mod reader_support;
use history_support::brute_rows::Model;
use proptest::prelude::*;
use reader_support::*;
use tililix_engine::storage::{
    BlockCache, HistoryBudget, HistorySnapshot, RowIndex, SealedRows, WidthStep,
    DEFAULT_CACHE_BYTES,
};

#[derive(Clone, Debug)]
enum Op {
    Seal(usize, usize),
    Compress,
    PruneLines(u64),
    Retreat(u64),
    Clear,
    Width(u16),
    Scan(usize),
}

#[allow(clippy::disallowed_types)] // proptest's `prop_oneof!` expands to `std::sync::Arc`
fn ops() -> impl Strategy<Value = Vec<Op>> {
    let op = prop_oneof![
        4 => (1usize..30, 1usize..200).prop_map(|(n, len)| Op::Seal(n, len)),
        1 => Just(Op::Compress),
        1 => (3u64..60).prop_map(Op::PruneLines),
        1 => (0u64..40).prop_map(Op::Retreat),
        1 => Just(Op::Clear),
        2 => prop::sample::select(vec![1u16, 2, 7, 30, 80]).prop_map(Op::Width),
        3 => (1usize..2000).prop_map(Op::Scan),
    ];
    prop::collection::vec(op, 1..14)
}

fn scan(snap: &HistorySnapshot, width: u16, bytes: usize) -> bool {
    let p = snap.advance_widths(
        width,
        WidthStep {
            max_scan_bytes: bytes,
        },
    );
    p.blocks_done == p.blocks_total
}

/// The index of `snap` equals one built from scratch, bounds the oracle, and (once counted)
/// equals the oracle on totals, positions and guesses.
fn check(snap: &HistorySnapshot, width: u16) -> Result<(), TestCaseError> {
    let m = Model::from_snapshot(snap);
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let t = snap.sealed_rows(width, &mut cache).unwrap();
    let fresh = RowIndex::rebuilt_for_test(snap, width, &mut cache).unwrap();
    prop_assert_eq!(t, fresh, "the shared index differs from a fresh one");
    prop_assert!(t.rows <= m.total(width));
    if t.exact {
        prop_assert_eq!(t.rows, m.total(width));
        for row in (0..t.rows).step_by(1 + (t.rows / 40) as usize) {
            let g = snap
                .guess_pos_at_row(width, row, &mut cache)
                .unwrap()
                .unwrap();
            prop_assert_eq!(Some(g.pos), m.pos_at_row(width, row));
        }
    } else {
        prop_assert!(snap
            .guess_pos_at_row(width, t.rows, &mut cache)
            .unwrap()
            .is_none());
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Catches: a slot kept past a prune, clear or retreat, an ordinal reused for another
    /// block, a width reset that loses counts, and a compression that looks like a new block.
    #[test]
    fn the_index_survives_the_history_events(script in ops()) {
        let mut rig = Rig::new(4, 30).small_blocks(3);
        let mut width = 30_u16;
        let mut n = 0_usize;
        for op in script {
            match op {
                Op::Seal(count, len) => {
                    for _ in 0..count {
                        n += 1;
                        let l = len + n * 7 % 90;
                        rig.line(&if n.is_multiple_of(5) { "\u{4e2d}".repeat(l / 2) } else { "k".repeat(l) });
                    }
                    rig.s.settle(&rig.t);
                }
                Op::Compress => {
                    rig.s.frozen_mut().compress_raw(usize::MAX, None);
                }
                Op::PruneLines(k) => rig.s.set_history_budget(budget_lines(k)),
                Op::Retreat(k) => {
                    let end = rig.s.frozen().frozen_end().get();
                    let from = id_at(end.saturating_sub(k).max(rig.s.frozen().first_line().get()));
                    rig.s.truncate_tail(from, false);
                }
                Op::Clear => rig.s.erase_scrollback(),
                Op::Width(w) => width = w,
                Op::Scan(b) => {
                    scan(&rig.s.history(), width, b);
                }
            }
            check(&rig.s.history(), width)?;
        }
        let snap = rig.s.history();
        converge(&snap, width, 8192);
        let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
        let t = snap.sealed_rows(width, &mut cache).unwrap();
        prop_assert!(t.exact);
        prop_assert_eq!(t.rows, Model::from_snapshot(&snap).total(width));
        check(&snap, width)?;
    }
}

/// Catches: front slots kept after the byte cap drops whole blocks, and totals that do not
/// shrink by exactly the rows of the dropped blocks.
#[test]
fn a_prune_at_the_byte_cap_drops_the_oldest_blocks_and_shrinks_the_totals() {
    let mut rig = Rig::new(4, 200).small_blocks(16);
    let big = |i: usize| format!("{i:05}{}", "p".repeat(1900));
    for i in 0..2400 {
        rig.line(&big(i));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    converge(&snap, 80, 1 << 20);
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let before = snap.sealed_rows(80, &mut cache).unwrap();
    assert!(before.exact);
    let first_before = snap.first_line();
    rig.s
        .set_history_budget(HistoryBudget::new(None, 2 << 20, 1 << 20).unwrap());
    let snap = rig.s.history();
    assert!(snap.first_line() > first_before, "blocks were dropped");
    let after = snap.sealed_rows(80, &mut cache).unwrap();
    assert!(
        after.exact,
        "the dropped blocks took only counted rows with them"
    );
    assert_eq!(after.rows, Model::from_snapshot(&snap).total(80));
    assert!(after.rows < before.rows);
    check(&snap, 80).unwrap();
    rig.lines(300, &"q".repeat(1900));
    rig.s.settle(&rig.t);
    check(&rig.s.history(), 80).unwrap();
}

/// Catches: a hidden-lines base that is an estimate, or one that is not carried across the
/// line cap moving inside the first block.
#[test]
fn a_line_cap_inside_the_first_block_keeps_the_base_exact() {
    let mut rig = Rig::new(4, 30).small_blocks(10);
    for i in 0..80 {
        rig.line(&"b".repeat(10 + i * 3));
    }
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
    for keep in [70_u64, 66, 63, 61, 55] {
        rig.s.set_history_budget(budget_lines(keep));
        let snap = rig.s.history();
        check(&snap, 12).unwrap();
        converge(&snap, 12, 4096);
        check(&snap, 12).unwrap();
        let m = Model::from_snapshot(&snap);
        let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
        let t = snap.sealed_rows(12, &mut cache).unwrap();
        assert_eq!((t.exact, t.rows), (true, m.total(12)), "keep {keep}");
    }
}
