use super::*;

fn k(line: LineId, byte: u32) -> Key {
    Key { line, byte }
}

fn keys(pairs: &[(u64, u32)]) -> Vec<Key> {
    pairs.iter().map(|&(l, b)| k(l, b)).collect()
}

/// Sorted unique keys on lines `0..45`, bytes `0..9`, from a seed.
fn random_keys(seed: u64) -> Vec<Key> {
    let mut rng = crate::search::testing::Rng::new(seed);
    let mut out = Vec::new();
    for line in 0..45 {
        for byte in 0..9 {
            if rng.next().is_multiple_of(7) {
                out.push(k(line, byte));
            }
        }
    }
    out
}

/// History below line 30, tail from it, known from `covered_from`.
fn split_set(all: &[Key], covered_from: LineId, complete: bool) -> MatchSet {
    let known: Vec<Key> = all
        .iter()
        .copied()
        .filter(|m| m.line >= covered_from)
        .collect();
    let cut = known.partition_point(|m| m.line < 30);
    let mut s = MatchSet::from_keys(&known[..cut], &known[cut..], false);
    s.set_coverage(covered_from, complete);
    s
}

fn model_pick(all: &[Key], anchor: Key, want: Want) -> Target {
    if all.is_empty() {
        return Target::NoMatch;
    }
    match want {
        Want::AtOrAbove => Target::Index(all.iter().rposition(|m| *m <= anchor).unwrap_or(0)),
        Want::AtOrBelow => Target::Index(
            all.iter()
                .position(|m| *m >= anchor)
                .unwrap_or(all.len() - 1),
        ),
    }
}

#[test]
fn set_binary_search_of_lines_in_view() {
    let s = MatchSet::from_keys(
        &keys(&[(1, 0), (1, 4), (3, 2), (7, 0), (7, 1), (7, 9)]),
        &keys(&[(10, 0), (10, 3)]),
        false,
    );
    let view = |r: Range<u64>| -> Vec<(u64, Vec<u32>)> {
        s.lines_in_view(r)
            .map(|(l, keys)| (l, keys.iter().map(|k| k.byte).collect()))
            .collect()
    };
    assert_eq!(view(1..4), vec![(1, vec![0, 4]), (3, vec![2])]);
    assert_eq!(view(7..11), vec![(7, vec![0, 1, 9]), (10, vec![0, 3])]);
    assert!(view(4..7).is_empty());
    assert!(view(5..5).is_empty());
    assert_eq!(view(0..100).len(), 4);
}

#[test]
fn set_selected_keeps_its_key_when_older_matches_appear() {
    let mut s = MatchSet::from_keys(&keys(&[(50, 0), (60, 2)]), &keys(&[(90, 1)]), false);
    let selected = k(60, 2);
    let (i, rank) = (s.index_of(selected).expect("kept"), s.k_of(1));
    assert!(s.push_older(&keys(&[(1, 0), (2, 0), (3, 3)]), 10_000));
    assert_eq!(
        s.index_of(selected),
        Some(i + 3),
        "its position moves, its key does not"
    );
    assert_eq!(s.get(i + 3), Some(selected));
    assert_eq!(
        s.k_of(i + 3),
        rank,
        "counted from the newest, its number stays"
    );
}

#[test]
fn set_counter_numbers_count_from_the_newest_and_only_the_total_grows() {
    let mut s = MatchSet::from_keys(&keys(&[(50, 0), (60, 2)]), &[], false);
    let newest = s.index_of(k(60, 2)).expect("kept");
    assert_eq!((s.k_of(newest), s.len()), (0, 2));
    s.push_older(&keys(&[(1, 0), (2, 0)]), 10_000);
    let newest = s.index_of(k(60, 2)).expect("kept");
    assert_eq!(
        (s.k_of(newest), s.len()),
        (0, 4),
        "older matches never renumber newer ones"
    );
    s.replace_tail(&keys(&[(90, 0)]));
    let newest_history = s.index_of(k(60, 2)).expect("kept");
    assert_eq!(s.k_of(newest_history), 1, "a newer match does");
}

#[test]
fn set_cut_from_drops_matches_at_or_above_end() {
    let mut s = MatchSet::from_keys(
        &keys(&[(1, 0), (5, 2), (6, 1), (9, 0)]),
        &keys(&[(20, 4)]),
        false,
    );
    s.cut_from(6);
    assert_eq!(s.history_len(), 2);
    assert_eq!(s.tail_len(), 1, "the tail is replaced every turn, not cut");
    assert_eq!(s.get(1), Some(k(5, 2)));
}

#[test]
fn set_pick_and_step_follow_the_old_rules() {
    for seed in 1..=40u64 {
        let all = random_keys(seed);
        let full = split_set(&all, 0, true);
        for line in 0..46 {
            for byte in [0, 3, 8] {
                let anchor = k(line, byte);
                for want in [Want::AtOrAbove, Want::AtOrBelow] {
                    assert_eq!(pick(&full, anchor, want), model_pick(&all, anchor, want));
                }
            }
        }
        let covered = seed % 40;
        let part = split_set(&all, covered, false);
        let offset = all.len() - part.len();
        for line in 0..46 {
            let anchor = k(line, 4);
            match pick(&part, anchor, Want::AtOrBelow) {
                Target::Index(i) => {
                    assert!(covered <= line);
                    assert_eq!(
                        Target::Index(i + offset),
                        model_pick(&all, anchor, Want::AtOrBelow)
                    );
                }
                Target::Wait => assert!(covered > line || part.is_empty()),
                Target::NoMatch => panic!("NoMatch before complete"),
            }
            if let Target::Index(i) = pick(&part, anchor, Want::AtOrAbove) {
                assert_eq!(
                    Target::Index(i + offset),
                    model_pick(&all, anchor, Want::AtOrAbove)
                );
            } else {
                assert!(all.iter().all(|m| m.line < covered || *m > anchor) || part.is_empty());
            }
        }
        // Steps: Next is older, Previous newer, both wrap; out of range = newest.
        let n = full.len();
        if n > 0 {
            for from in 0..n {
                assert_eq!(step(&full, from, Nav::Next), (from + n - 1) % n);
                assert_eq!(step(&full, from, Nav::Previous), (from + 1) % n);
            }
            assert_eq!(step(&full, n + 9, Nav::Next), (2 * n - 2) % n);
        }
    }
    let empty = MatchSet::new();
    assert_eq!(step(&empty, 3, Nav::Next), 0);
    assert_eq!(pick(&empty, k(0, 0), Want::AtOrBelow), Target::Wait);
    let mut done = MatchSet::new();
    done.set_coverage(0, true);
    assert_eq!(pick(&done, k(0, 0), Want::AtOrBelow), Target::NoMatch);
}

#[test]
fn set_marks_input_is_sorted_and_distinct() {
    let s = MatchSet::from_keys(
        &keys(&[(1, 0), (1, 4), (3, 2), (7, 0), (7, 1)]),
        &keys(&[(10, 0), (10, 3), (12, 0)]),
        false,
    );
    assert_eq!(s.marks_input(), vec![1, 3, 7, 10, 12]);
}

#[test]
fn set_cap_keeps_the_newest_10000_plus_all_tail() {
    let older: Vec<Key> = (0..15_000).map(|i| k(i, 0)).collect();
    let mut s = MatchSet::new();
    assert!(!s.push_older(&older, 10_000), "the cap was hit");
    assert!(s.capped());
    assert_eq!(s.history_len(), 10_000);
    assert_eq!(s.get(0), Some(k(5_000, 0)), "the newest are kept");
    s.replace_tail(&(0..50).map(|i| k(20_000 + i, 0)).collect::<Vec<_>>());
    assert_eq!(s.len(), 10_050);
    s.push_newer(&[k(16_000, 0)], 10_000);
    assert_eq!(
        s.history_len(),
        10_000,
        "a newer match pushes out the oldest"
    );
    assert_eq!(s.get(0), Some(k(5_001, 0)));
}

#[test]
fn set_drop_below_clears_the_cap_only_when_a_kept_match_goes() {
    let mut s = MatchSet::new();
    s.push_older(&(10..20).map(|i| k(i, 0)).collect::<Vec<_>>(), 5);
    assert!(s.capped());
    s.drop_below(14);
    assert!(s.capped(), "the oldest kept match is line 15");
    s.drop_below(16);
    assert!(
        !s.capped(),
        "everything the cap left out was older, and is pruned"
    );
    assert_eq!(s.history_len(), 4);
}

#[test]
fn set_insert_sorted_merges_rescanned_lines_into_history() {
    let mut s = MatchSet::from_keys(&keys(&[(1, 0), (5, 2), (9, 0)]), &keys(&[(20, 4)]), false);
    s.insert_sorted(&keys(&[(2, 1), (5, 2), (7, 0), (7, 3)]), 10_000);
    let all: Vec<Key> = (0..s.len()).filter_map(|i| s.get(i)).collect();
    assert_eq!(
        all,
        keys(&[(1, 0), (2, 1), (5, 2), (7, 0), (7, 3), (9, 0), (20, 4)])
    );
    assert_eq!(s.history_len(), 6, "a key already there is not doubled");
    s.insert_sorted(&keys(&[(3, 0), (4, 0)]), 6);
    assert_eq!(s.history_len(), 6);
    assert!(s.capped(), "past the cap the oldest go");
    assert_eq!(s.get(0), Some(k(3, 0)));
}

mod edits {
    use super::*;
    use crate::search::matcher::{scan_chunk, ChunkBase, ScanBudget, Scanner};

    /// Lines of text, some holding the needle `ab`.
    fn lines(tag: &str, n: u64) -> Vec<String> {
        (0..n)
            .map(|i| {
                if i % 3 == 0 {
                    format!("{tag}{i} ab ab")
                } else {
                    format!("{tag}{i} x")
                }
            })
            .collect()
    }

    fn scan(text: &[String], first_line: u64) -> Vec<Key> {
        let s = Scanner::new(b"ab").expect("needle");
        let joined: String = text.iter().map(|l| format!("{l}\n")).collect();
        let mut out = Vec::new();
        let base = ChunkBase {
            first_line,
            skip: 0,
            continues: false,
        };
        scan_chunk(
            &s,
            joined.as_bytes(),
            base,
            None,
            &mut ScanBudget::new(usize::MAX),
            &mut out,
        );
        out
    }

    fn all(s: &MatchSet) -> Vec<Key> {
        (0..s.len()).filter_map(|i| s.get(i)).collect()
    }

    fn model_rewrite(model: &mut [String], from: u64, to: u64) {
        for (i, line) in model[from as usize..to as usize].iter_mut().enumerate() {
            *line = format!("N{i} ab ab ab");
        }
    }

    #[test]
    fn set_a_rewrite_then_a_rescan_equals_a_fresh_scan() {
        let mut model = lines("L", 40);
        let mut set = MatchSet::from_keys(&scan(&model, 0), &[], false);
        for (from, to) in [(10, 14), (30, 31), (2, 9)] {
            model_rewrite(&mut model, from, to);
            set.remove_lines(from..to);
            set.insert_sorted(&scan(&model[from as usize..to as usize], from), 10_000);
            assert_eq!(all(&set), scan(&model, 0), "rewrite {from}..{to}");
        }
    }
}
