//! Sweep planning over every mark vector of three ids and every free list of up to three entries drawn from
//! in-range, repeated, zero and out-of-range ids: every list length and every repetition pattern.

use tililix_engine::storage::kernels::sweep_plan;

const IDS: [u32; 6] = [0, 1, 2, 3, 7, u32::MAX];

fn free_lists() -> Vec<Vec<u32>> {
    let mut lists = vec![Vec::new()];
    for a in IDS {
        lists.push(vec![a]);
        for b in IDS {
            lists.push(vec![a, b]);
            for c in IDS {
                lists.push(vec![a, b, c]);
            }
        }
    }
    lists
}

#[test]
fn the_sweep_keeps_marked_ids_and_frees_the_rest_for_every_small_input() {
    let mut cases = 0_u32;
    for bits in 0..8_u8 {
        let marks = [bits & 1 != 0, bits & 2 != 0, bits & 4 != 0];
        for free in free_lists() {
            let plan = sweep_plan(&marks, &free);
            cases += 1;
            for (n, &id) in plan.new_free.iter().enumerate() {
                let i = id as usize;
                assert!(
                    (1..3).contains(&i),
                    "{marks:?} {free:?}: id {id} is not a real id"
                );
                assert!(!marks[i], "{marks:?} {free:?}: marked id {id} is free");
                assert!(
                    !plan.new_free[n + 1..].contains(&id),
                    "{marks:?} {free:?}: {id} twice"
                );
            }
            for i in 1..3_usize {
                if !marks[i] {
                    assert!(
                        plan.new_free.contains(&(i as u32)),
                        "{marks:?} {free:?}: unmarked id {i} is lost"
                    );
                }
            }
            for &id in &plan.freed_ids {
                assert!(plan.new_free.contains(&id));
                assert!(
                    !free.contains(&id),
                    "{marks:?} {free:?}: {id} was already free"
                );
            }
            assert!(
                plan.freed_ids.windows(2).all(|w| w[0] < w[1]),
                "freed ids ascend"
            );
            // Exactly the unmarked ids that were not already free are freed.
            let expect: Vec<u32> = (1..3_u32)
                .filter(|&i| !marks[i as usize] && !free.contains(&i))
                .collect();
            assert_eq!(plan.freed_ids, expect, "{marks:?} {free:?}");
        }
    }
    assert_eq!(cases, 8 * (1 + 6 + 36 + 216));
}
