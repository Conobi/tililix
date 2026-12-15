//! Kani proofs for `rotate_region`: the slot table stays a permutation with its inverse, and a
//! rotation moves only the rows it is asked to.
//!
//! Written here and run in the batched formal pass: `cargo kani -p tililix-engine --harness rotate_region`.

use super::rotate_region;

const N: usize = 8;

/// An arbitrary permutation of `0..N` and its inverse.
fn any_table() -> ([u16; N], [u16; N]) {
    let rows: [u16; N] = kani::any();
    for i in 0..N {
        kani::assume(usize::from(rows[i]) < N);
        for j in (i + 1)..N {
            kani::assume(rows[i] != rows[j]);
        }
    }
    let mut inverse = [0_u16; N];
    for (row, &slot) in rows.iter().enumerate() {
        inverse[usize::from(slot)] = row as u16;
    }
    (rows, inverse)
}

#[kani::proof]
#[kani::unwind(10)]
fn rotate_region_keeps_a_permutation() {
    let (mut rows, mut inverse) = any_table();
    let before = rows;
    let top: u16 = kani::any();
    let bottom: u16 = kani::any();
    let n: u16 = kani::any();
    let up: bool = kani::any();
    kani::assume(top <= bottom && usize::from(bottom) < N);
    kani::assume(n <= bottom - top + 1);

    rotate_region(&mut rows, &mut inverse, top, bottom, n, up);

    for row in 0..N {
        assert!(usize::from(rows[row]) < N);
        assert_eq!(usize::from(inverse[usize::from(rows[row])]), row);
        for other in (row + 1)..N {
            assert_ne!(rows[row], rows[other]);
        }
        if row < usize::from(top) || row > usize::from(bottom) {
            assert_eq!(rows[row], before[row]);
        }
    }
    let len = usize::from(bottom - top) + 1;
    let k = usize::from(n);
    for i in 0..len {
        let from = if up {
            (i + k) % len
        } else {
            (i + len - k) % len
        };
        assert_eq!(rows[usize::from(top) + i], before[usize::from(top) + from]);
    }
}

#[kani::proof]
#[kani::unwind(10)]
fn rotate_region_ignores_an_invalid_range() {
    let (mut rows, mut inverse) = any_table();
    let (rows0, inverse0) = (rows, inverse);
    let top: u16 = kani::any();
    let bottom: u16 = kani::any();
    let n: u16 = kani::any();
    let in_range =
        top <= bottom && usize::from(bottom) < N && usize::from(n) <= usize::from(bottom - top) + 1;
    kani::assume(!in_range);
    rotate_region(&mut rows, &mut inverse, top, bottom, n, kani::any());
    assert_eq!(rows, rows0);
    assert_eq!(inverse, inverse0);
}
