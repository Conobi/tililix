//! The prune planner against a brute-force reference.

use proptest::prelude::*;
use tililix_engine::storage::history::{prune_plan, PruneCaps};

/// A block as `(lines, bytes)`; ids run on from `first_block_start`.
type Blk = (u64, u64);

fn run(first: u64, blocks: &[Blk], tail: u64, caps: PruneCaps) -> (u64, usize) {
    // Block ends from the first block's start (0 here) onwards.
    let mut ends = Vec::new();
    let mut at = 0;
    for (n, b) in blocks {
        at += n;
        ends.push((at, *b));
    }
    let frozen_end = at + tail;
    let stored: u64 = blocks.iter().map(|b| b.1).sum();
    let plan = prune_plan(first, frozen_end, stored, caps, ends.into_iter());
    (plan.new_first, plan.blocks_dropped)
}

/// The smallest `new_first` that meets both caps, found by trying every candidate in order.
fn reference(first: u64, blocks: &[Blk], tail: u64, caps: PruneCaps) -> (u64, usize) {
    let mut ends = Vec::new();
    let mut at = 0;
    for (n, _) in blocks {
        at += n;
        ends.push(at);
    }
    let frozen_end = at + tail;
    let floor = caps
        .max_lines
        .map_or(first, |m| first.max(frozen_end.saturating_sub(m)));
    let mut candidates = vec![floor];
    candidates.extend(ends.iter().copied().filter(|&e| e > floor));
    for nf in candidates {
        let kept: u64 = blocks
            .iter()
            .zip(&ends)
            .filter(|(_, &e)| e > nf)
            .map(|(b, _)| b.1)
            .sum();
        let any = ends.iter().any(|&e| e > nf);
        if kept <= caps.max_stored_bytes || !any {
            let dropped = ends.iter().filter(|&&e| e <= nf).count();
            return (nf, dropped);
        }
    }
    unreachable!("the last block end always qualifies")
}

#[test]
fn every_small_configuration_matches_the_reference() {
    let sizes = [(1_u64, 1_u64), (2, 3), (3, 5)];
    let mut checked = 0;
    for nblocks in 0..=4 {
        for pick in 0..sizes.len().pow(nblocks as u32) {
            let blocks: Vec<Blk> = (0..nblocks)
                .map(|i| sizes[(pick / sizes.len().pow(i as u32)) % sizes.len()])
                .collect();
            let total: u64 = blocks.iter().map(|b| b.0).sum();
            for tail in 0..=3 {
                for first in 0..=total.min(2) {
                    for max_lines in std::iter::once(None).chain((1..=total + tail + 1).map(Some)) {
                        for cap in [0_u64, 1, 4, 7, 100] {
                            let caps = PruneCaps {
                                max_lines,
                                max_stored_bytes: cap,
                            };
                            assert_eq!(
                                run(first, &blocks, tail, caps),
                                reference(first, &blocks, tail, caps),
                                "first {first} blocks {blocks:?} tail {tail} caps {caps:?}"
                            );
                            checked += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(checked > 10_000, "the grid ran: {checked}");
}

proptest! {
    #[test]
    fn large_inputs_match_the_reference_and_hold_the_invariants(
        blocks in proptest::collection::vec((1_u64..4096, 1_u64..(1 << 22)), 0..40),
        tail in 0_u64..4096,
        max_lines in proptest::option::of(1_u64..200_000),
        cap in 0_u64..(1 << 28),
        first_off in 0_u64..64,
    ) {
        let total: u64 = blocks.iter().map(|b| b.0).sum();
        let first = first_off.min(total);
        let caps = PruneCaps { max_lines, max_stored_bytes: cap };
        let got = run(first, &blocks, tail, caps);
        prop_assert_eq!(got, reference(first, &blocks, tail, caps));
        prop_assert!(got.0 >= first && got.0 <= total + tail);
        if let Some(m) = max_lines {
            prop_assert!(total + tail - got.0 <= m);
        }
    }
}

#[test]
fn the_planner_never_pulls_more_blocks_than_it_drops_plus_one() {
    let mut pulled = 0;
    let blocks = (1..=1000_u64).map(|i| (i * 10, 100_u64));
    let plan = prune_plan(
        0,
        10_000_000,
        100_000,
        PruneCaps {
            max_lines: None,
            max_stored_bytes: u64::MAX,
        },
        blocks.inspect(|_| pulled += 1),
    );
    assert_eq!((plan.new_first, plan.blocks_dropped), (0, 0));
    assert_eq!(pulled, 1, "under both limits one block is looked at");
}

mod history_support;
use history_support::{frozen_lines, Rig};
use tililix_engine::storage::{HistoryBudget, HistoryMode};

fn limited(rig: &mut Rig, lines: u64) {
    let b = HistoryBudget::new(Some(lines), 1 << 30, 1 << 20).unwrap();
    rig.s.set_history_mode(HistoryMode::On(b));
}

/// Catches: `new_first` computed from the sealed lines only (the tail's closed lines would
/// then sit above the limit), or an off-by-one in `frozen_end - max_lines`.
#[test]
fn limit_is_exact_in_lines() {
    let mut rig = Rig::new(4, 40).small_blocks(8);
    limited(&mut rig, 100);
    let mut printed = 0_u64;
    for n in [10_usize, 120, 333, 1000] {
        rig.lines(n, "row ");
        printed += n as u64;
        rig.s.settle(&rig.t);
        let kept = rig.s.frozen().frozen_end().get() - rig.s.frozen().first_line().get();
        // Three lines still sit on the four-row grid (the cursor row is blank).
        assert_eq!(kept, (printed - 3).min(100), "after {n} more lines");
    }
    let texts = frozen_lines(&rig.s);
    assert_eq!(texts.len(), 100);
    assert_eq!(texts.last().unwrap(), "row 996");
}

#[test]
fn the_limit_counts_lines_not_rows_so_a_width_change_loses_none() {
    let mut rig = Rig::new(4, 40).small_blocks(8);
    limited(&mut rig, 50);
    rig.lines(
        200,
        "a long enough line to wrap more than once at ten columns ",
    );
    rig.s.settle(&rig.t);
    let before = rig.frozen_lines();
    assert_eq!(before.len(), 50);
    rig.resize(4, 10, true, false);
    let after = frozen_lines(&rig.s);
    // Rows that scroll off at the new width are new lines, so the oldest ones leave: the count
    // stays at the limit and what remains of the old lines is intact and in order.
    assert_eq!(after.len(), 50, "the limit counts lines, not rows");
    let at = before
        .iter()
        .position(|l| *l == after[0])
        .expect("the oldest kept line is one of the old ones");
    // Only the line above the last one leaves the grid, so exactly one old line is lost.
    assert_eq!(at, 1, "no line is lost beyond the cap");
    assert!(
        after.last().unwrap().ends_with(" 198"),
        "{:?}",
        after.last()
    );
    assert_eq!(
        after[..before.len() - at],
        before[at..],
        "history is width-free"
    );
}

/// Catches: a stored-bytes loop that stops one block early, or counts compressed bytes only.
#[test]
fn stored_cap_holds() {
    let mut rig = Rig::new(4, 100).small_blocks(64);
    let cap = 2 << 20;
    rig.s.set_history_mode(HistoryMode::On(
        HistoryBudget::new(None, cap, 1 << 20).unwrap(),
    ));
    let mut x = 0x9E37_79B9_u32;
    for _ in 0..40_000 {
        let line: String = (0..80)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                char::from(b'a' + (x % 26) as u8)
            })
            .collect();
        rig.line(&line);
        assert!(
            rig.s.frozen().stored_bytes() <= cap + 64 * 1024,
            "cap plus one block"
        );
    }
    rig.s.settle(&rig.t);
    assert!(
        rig.s.frozen().first_line().get() > tililix_engine::storage::LineId::ORIGIN.get(),
        "the front was pruned"
    );
    assert!(rig.s.frozen().stored_bytes() <= cap);
}

/// Catches: pruned ids being renumbered, or an id reused for other text.
#[test]
fn frozen_line_ids_never_reused() {
    let mut rig = Rig::new(4, 30).small_blocks(4);
    limited(&mut rig, 40);
    let mut seen: std::collections::BTreeMap<u64, String> = Default::default();
    for round in 0..30 {
        rig.lines(25, &format!("r{round} "));
        rig.s.settle(&rig.t);
        let f = rig.s.frozen();
        for raw in f.first_line().get()..f.frozen_end().get() {
            let text = f.line(history_support::id_at(raw)).unwrap().unwrap().text;
            assert_eq!(
                seen.entry(raw).or_insert_with(|| text.clone()),
                &text,
                "id {raw}"
            );
        }
    }
    assert!(seen.len() > 400);
}

#[test]
fn a_line_limit_of_one_with_everything_in_the_open_tail_keeps_exactly_one() {
    let mut rig = Rig::new(4, 30);
    limited(&mut rig, 1);
    rig.lines(10, "x");
    rig.s.settle(&rig.t);
    assert_eq!(rig.s.frozen().blocks().count(), 0, "nothing sealed yet");
    assert_eq!(frozen_lines(&rig.s).len(), 1);
}

#[test]
fn lowering_the_budget_prunes_at_once_and_a_raise_keeps_what_is_left() {
    let mut rig = Rig::new(4, 30).small_blocks(4);
    rig.lines(200, "n");
    rig.s.settle(&rig.t);
    let all = rig.s.frozen().frozen_end().get() - rig.s.frozen().first_line().get();
    assert!(all >= 190);
    rig.s
        .set_history_budget(HistoryBudget::new(Some(60), 1 << 30, 1 << 20).unwrap());
    assert_eq!(frozen_lines(&rig.s).len(), 60);
    rig.s
        .set_history_budget(HistoryBudget::new(Some(500), 1 << 30, 1 << 20).unwrap());
    assert_eq!(
        frozen_lines(&rig.s).len(),
        60,
        "a raise cannot bring lines back"
    );
}
