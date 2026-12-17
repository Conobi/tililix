//! The row plan: which rows of the previous capture a new capture can keep or move instead of copying.
//!
//! Pure integer logic over raw uids and stamps.

/// Raw uid of a frame row that shows no live row. Grid uids start at 1, so it never matches one.
pub(crate) const NO_UID: u64 = 0;

/// What a capture does for one window row.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum RowPlan {
    /// The row held at the same index is still current.
    Keep,
    /// The row held at index `from` is still current and now sits here.
    Move {
        /// Index of the held row.
        from: u16,
    },
    /// Copy the live row.
    Copy,
}

/// Row comparisons the fallback search of one plan may spend: linear in the rows, so the lock
/// hold stays O(rows) however a hostile stream scrambled them.
pub(crate) const fn scan_budget(rows: usize) -> usize {
    rows.saturating_mul(4).saturating_add(64)
}

/// Whether held row `j` can still be claimed for `uid`.
fn claimable(held: &[u64], used: &[bool], j: usize, uid: u64) -> bool {
    held.get(j) == Some(&uid) && used.get(j) == Some(&false)
}

/// The held index of `uid` and the comparisons it cost: the same index, the guess, then a search
/// that spends from `budget` and gives up when it is gone.
fn find(
    held: &[u64],
    used: &[bool],
    uid: u64,
    same: usize,
    guess: usize,
    budget: &mut usize,
) -> (Option<usize>, usize) {
    if claimable(held, used, same, uid) {
        return (Some(same), 1);
    }
    if claimable(held, used, guess, uid) {
        return (Some(guess), 2);
    }
    let mut spent = 2_usize;
    for (j, &candidate) in held.iter().enumerate() {
        if *budget == 0 {
            break;
        }
        *budget = budget.saturating_sub(1);
        spent = spent.saturating_add(1);
        if candidate == uid && used.get(j) == Some(&false) {
            return (Some(j), spent);
        }
    }
    (None, spent)
}

/// Plans one capture. `held[i]` is the raw uid of the frame's row `i` (`NO_UID` for none),
/// `live[i]` the `(uid, changed_at)` of the engine's row `i`, `seen` the clock value of the
/// frame's last capture. Fills `out` with one step per live row and returns the comparisons spent.
///
/// A held row is reused only for the same non-zero uid, only while `changed_at <= seen`, and at
/// most once (`used` is scratch). Lookup tries the same index, then the index after the previous
/// match (a scroll moves whole runs), then a search bounded by [`scan_budget`]; a row the budget
/// cannot find is copied, which is always correct.
#[inline(never)]
pub(crate) fn plan_rows(
    held: &[u64],
    live: &[(u64, u64)],
    seen: u64,
    used: &mut Vec<bool>,
    out: &mut Vec<RowPlan>,
) -> usize {
    out.clear();
    used.clear();
    used.resize(held.len(), false);
    let mut budget = scan_budget(held.len());
    let mut spent = 0_usize;
    let mut guess = 0_usize;
    for (i, &(uid, changed_at)) in live.iter().enumerate() {
        let mut step = RowPlan::Copy;
        if uid != NO_UID && changed_at <= seen {
            let (found, cost) = find(held, used, uid, i, guess, &mut budget);
            spent = spent.saturating_add(cost);
            if let Some(j) = found {
                if let Ok(from) = u16::try_from(j) {
                    if let Some(flag) = used.get_mut(j) {
                        *flag = true;
                    }
                    guess = j.saturating_add(1);
                    step = if j == i {
                        RowPlan::Keep
                    } else {
                        RowPlan::Move { from }
                    };
                }
            }
        }
        out.push(step);
    }
    spent
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(held: &[u64], live: &[(u64, u64)], seen: u64) -> (Vec<RowPlan>, usize) {
        let (mut used, mut out) = (Vec::new(), Vec::new());
        let spent = plan_rows(held, live, seen, &mut used, &mut out);
        (out, spent)
    }

    #[test]
    fn an_untouched_row_at_the_same_index_is_kept() {
        let (plan, _) = run(&[5, 6], &[(5, 1), (6, 1)], 9);
        assert_eq!(plan, [RowPlan::Keep, RowPlan::Keep]);
    }

    #[test]
    fn a_row_changed_after_the_capture_is_copied_even_when_held() {
        let (plan, _) = run(&[5, 6], &[(5, 10), (6, 1)], 9);
        assert_eq!(plan, [RowPlan::Copy, RowPlan::Keep]);
    }

    #[test]
    fn a_stamp_equal_to_seen_is_not_a_change() {
        let (plan, _) = run(&[5], &[(5, 9)], 9);
        assert_eq!(plan, [RowPlan::Keep]);
    }

    #[test]
    fn a_row_the_frame_does_not_hold_is_copied() {
        let (plan, _) = run(&[5], &[(7, 1)], 9);
        assert_eq!(plan, [RowPlan::Copy]);
    }

    #[test]
    fn a_scroll_up_moves_a_whole_run_and_copies_the_new_row() {
        let (plan, spent) = run(&[1, 2, 3, 4], &[(2, 1), (3, 1), (4, 1), (5, 10)], 9);
        assert_eq!(
            plan,
            [
                RowPlan::Move { from: 1 },
                RowPlan::Move { from: 2 },
                RowPlan::Move { from: 3 },
                RowPlan::Copy
            ]
        );
        assert!(spent <= 12, "a one-line scroll must not search: {spent}");
    }

    #[test]
    fn a_scroll_down_moves_a_run_the_other_way() {
        let (plan, _) = run(&[1, 2, 3, 4], &[(9, 10), (1, 1), (2, 1), (3, 1)], 9);
        assert_eq!(
            plan,
            [
                RowPlan::Copy,
                RowPlan::Move { from: 0 },
                RowPlan::Move { from: 1 },
                RowPlan::Move { from: 2 }
            ]
        );
    }

    #[test]
    fn a_duplicate_uid_claims_a_held_row_once() {
        let (plan, _) = run(&[7], &[(7, 1), (7, 1)], 9);
        assert_eq!(plan, [RowPlan::Keep, RowPlan::Copy]);
    }

    #[test]
    fn the_row_without_a_uid_is_never_reused() {
        let (plan, _) = run(&[NO_UID, NO_UID], &[(NO_UID, 1), (NO_UID, 1)], 9);
        assert_eq!(plan, [RowPlan::Copy, RowPlan::Copy]);
    }

    #[test]
    fn an_empty_frame_copies_every_row() {
        assert_eq!(
            run(&[], &[(1, 1), (2, 1)], 9).0,
            [RowPlan::Copy, RowPlan::Copy]
        );
        assert!(run(&[], &[], 9).0.is_empty());
    }

    #[test]
    fn rows_beyond_the_u16_range_are_copied_not_cut() {
        let held: Vec<u64> = (1..=70_001).collect();
        let (plan, _) = run(&held, &[(70_001, 1)], 9);
        assert_eq!(plan, [RowPlan::Copy], "index 70,000 has no u16 name");
    }

    #[test]
    fn a_scrambled_frame_stays_inside_the_scan_budget() {
        let n = 4096_u64;
        let held: Vec<u64> = (1..=n).collect();
        let live: Vec<(u64, u64)> = (1..=n).rev().map(|uid| (uid, 1)).collect();
        let (plan, spent) = run(&held, &live, 9);
        let rows = held.len();
        assert!(
            spent <= rows.saturating_mul(2).saturating_add(scan_budget(rows)),
            "spent {spent} comparisons on {rows} rows"
        );
        for (i, step) in plan.iter().enumerate() {
            match *step {
                RowPlan::Keep => assert_eq!(held[i], live[i].0),
                RowPlan::Move { from } => assert_eq!(held[usize::from(from)], live[i].0),
                RowPlan::Copy => {}
            }
        }
        assert!(
            plan.contains(&RowPlan::Copy),
            "the budget must run out on a full reversal"
        );
    }

    /// Every list of up to `max_len` symbols of `alphabet`.
    fn all_lists<T: Copy>(alphabet: &[T], max_len: usize) -> Vec<Vec<T>> {
        let mut all = vec![Vec::new()];
        let mut frontier: Vec<Vec<T>> = vec![Vec::new()];
        for _ in 0..max_len {
            let mut next = Vec::new();
            for list in &frontier {
                for &symbol in alphabet {
                    let mut longer = list.clone();
                    longer.push(symbol);
                    next.push(longer);
                }
            }
            all.extend(next.iter().cloned());
            frontier = next;
        }
        all
    }

    fn distinct_non_zero(uids: impl Iterator<Item = u64>) -> bool {
        let uids: Vec<u64> = uids.filter(|uid| *uid != NO_UID).collect();
        uids.iter()
            .enumerate()
            .all(|(i, uid)| !uids[i + 1..].contains(uid))
    }

    /// Plan soundness over every small case: held lists of
    /// up to three rows over four uids (0 is "none"), live lists of up to three rows over four
    /// uids and two stamps (one before `seen`, one after).
    #[test]
    fn plans_are_sound_for_every_small_list() {
        let seen = 5;
        let live_symbols: Vec<(u64, u64)> = (0..=3).flat_map(|uid| [(uid, 1), (uid, 9)]).collect();
        for held in all_lists(&[0_u64, 1, 2, 3], 3) {
            for live in all_lists(&live_symbols, 3) {
                let (plan, _) = run(&held, &live, seen);
                assert_eq!(plan.len(), live.len(), "{held:?} {live:?}");
                let mut claimed = vec![false; held.len()];
                for (i, step) in plan.iter().enumerate() {
                    let (uid, at) = live[i];
                    let from = match *step {
                        RowPlan::Keep => Some(i),
                        RowPlan::Move { from } => Some(usize::from(from)),
                        RowPlan::Copy => None,
                    };
                    if let Some(j) = from {
                        assert!(j < held.len(), "{held:?} {live:?} {plan:?}");
                        assert_eq!(held[j], uid, "{held:?} {live:?} {plan:?}");
                        assert!(uid != NO_UID && at <= seen, "{held:?} {live:?} {plan:?}");
                        assert!(!claimed[j], "held row {j} reused twice: {held:?} {live:?}");
                        claimed[j] = true;
                    }
                }
                let unique = distinct_non_zero(held.iter().copied())
                    && distinct_non_zero(live.iter().map(|l| l.0));
                if unique {
                    for (i, step) in plan.iter().enumerate() {
                        let (uid, at) = live[i];
                        if uid != NO_UID && at <= seen && held.contains(&uid) {
                            assert_ne!(*step, RowPlan::Copy, "{held:?} {live:?} {plan:?}");
                        }
                    }
                }
            }
        }
    }
}
