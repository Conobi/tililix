//! Boundary grid for `staging_next` over edge values of all four 64-bit arguments.

use tililix_engine::graphics::kernels::staging_next;

const EDGES: [u64; 9] = [
    0,
    1,
    2,
    3,
    4096,
    u64::MAX / 2,
    u64::MAX - 1,
    u64::MAX,
    1 << 40,
];

#[test]
fn the_next_staging_size_is_forward_bounded_and_on_the_step() {
    for &held in &EDGES {
        for &needed in &EDGES {
            for &step in &EDGES {
                for &loading_max in &EDGES {
                    if held >= needed {
                        continue;
                    }
                    let next = staging_next(held, needed, step, loading_max);
                    let ceiling = loading_max.max(needed);
                    assert!(next > held && next <= ceiling);
                    if step == 0 {
                        assert_eq!(next, ceiling);
                    } else if next < ceiling {
                        assert_eq!(next % step, 0);
                        assert!(next - held <= step);
                    }
                }
            }
        }
    }
}
