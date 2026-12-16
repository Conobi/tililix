//! The screen-row to slot table: scrolling permutes slot numbers and never moves a row's cells.

/// Rotates screen rows `top..=bottom` of `rows` (screen row to slot) by `n` and re-points `inverse`
/// (slot to screen row). `up` moves the first `n` entries to the end of the range, otherwise the
/// last `n` to its start. An invalid range or an `n` above the range length changes nothing.
pub(crate) fn rotate_region(
    rows: &mut [u16],
    inverse: &mut [u16],
    top: u16,
    bottom: u16,
    n: u16,
    up: bool,
) {
    let lo = usize::from(top);
    let k = usize::from(n);
    let Some(span) = rows.get_mut(lo..=usize::from(bottom)) else {
        return;
    };
    if k == 0 || k > span.len() {
        return;
    }
    if up {
        span.rotate_left(k);
    } else {
        span.rotate_right(k);
    }
    // `bottom` indexed `rows`, so every row number of the span fits `u16`.
    let mut row = top;
    for &slot in span.iter() {
        if let Some(entry) = inverse.get_mut(usize::from(slot)) {
            *entry = row;
        }
        row = row.wrapping_add(1);
    }
}

/// The permutation between screen rows and row slots, with its inverse.
#[derive(Clone, Debug)]
pub(crate) struct Order {
    pub(super) rows: Vec<u16>,
    inverse: Vec<u16>,
}

impl Order {
    pub(crate) fn identity(n: u16) -> Order {
        let rows: Vec<u16> = (0..n).collect();
        Order {
            inverse: rows.clone(),
            rows,
        }
    }

    /// The slot holding screen row `row`.
    pub(crate) fn slot_of(&self, row: u16) -> Option<u16> {
        self.rows.get(usize::from(row)).copied()
    }

    /// The screen row that slot `slot` is at.
    pub(crate) fn row_of(&self, slot: u16) -> Option<u16> {
        self.inverse.get(usize::from(slot)).copied()
    }

    pub(crate) fn rotate(&mut self, top: u16, bottom: u16, n: u16, up: bool) {
        rotate_region(&mut self.rows, &mut self.inverse, top, bottom, n, up);
    }

    /// Whether `rows` is a permutation and `inverse` is its inverse.
    pub(crate) fn is_consistent(&self) -> bool {
        self.rows.len() == self.inverse.len()
            && self.rows.iter().enumerate().all(|(row, &slot)| {
                self.inverse.get(usize::from(slot)).copied() == u16::try_from(row).ok()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every permutation of five rows, every region and every count, both ways: the table stays a permutation
    /// with its inverse, rows outside the region are untouched, and the region is rotated by exactly `n`.
    #[test]
    fn rotate_region_over_every_permutation_region_and_count() {
        fn permutations(n: u16) -> Vec<Vec<u16>> {
            if n == 0 {
                return vec![vec![]];
            }
            let mut all = Vec::new();
            for tail in permutations(n - 1) {
                for at in 0..=tail.len() {
                    let mut p = tail.clone();
                    p.insert(at, n - 1);
                    all.push(p);
                }
            }
            all
        }
        const N: u16 = 5;
        for table in permutations(N) {
            let mut inverse = vec![0_u16; usize::from(N)];
            for (row, &slot) in table.iter().enumerate() {
                inverse[usize::from(slot)] = row as u16;
            }
            // Regions past the screen and counts past the region too: they must change nothing.
            for top in 0..N + 2 {
                for bottom in 0..N + 2 {
                    for n in 0..N + 3 {
                        for up in [true, false] {
                            let (mut rows, mut inv) = (table.clone(), inverse.clone());
                            rotate_region(&mut rows, &mut inv, top, bottom, n, up);
                            let valid = top <= bottom && bottom < N && n <= bottom - top + 1;
                            if !valid || n == 0 {
                                assert_eq!((&rows, &inv), (&table, &inverse));
                                continue;
                            }
                            let len = usize::from(bottom - top) + 1;
                            for i in 0..len {
                                let k = usize::from(n);
                                let from = if up {
                                    (i + k) % len
                                } else {
                                    (i + len - k) % len
                                };
                                assert_eq!(
                                    rows[usize::from(top) + i],
                                    table[usize::from(top) + from]
                                );
                            }
                            for r in 0..usize::from(N) {
                                if r < usize::from(top) || r > usize::from(bottom) {
                                    assert_eq!(rows[r], table[r]);
                                }
                                assert_eq!(usize::from(inv[usize::from(rows[r])]), r);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Every `(top, bottom, n, up)` on five rows: a permutation, nothing outside the range touched,
    /// the inverse in step, and the rotation is the stated one.
    #[test]
    fn rotate_region_is_a_permutation_for_every_small_case() {
        const ROWS: u16 = 5;
        for top in 0..ROWS {
            for bottom in top..ROWS {
                for n in 0..=(bottom - top + 1) {
                    for up in [true, false] {
                        let mut order = Order::identity(ROWS);
                        // start from a non-identity table so the test is not trivially symmetric
                        order.rotate(0, ROWS - 1, 2, true);
                        let before: Vec<u16> =
                            (0..ROWS).map(|r| order.slot_of(r).unwrap()).collect();
                        order.rotate(top, bottom, n, up);
                        let after: Vec<u16> =
                            (0..ROWS).map(|r| order.slot_of(r).unwrap()).collect();

                        let mut sorted = after.clone();
                        sorted.sort_unstable();
                        assert_eq!(
                            sorted,
                            (0..ROWS).collect::<Vec<_>>(),
                            "permutation {top} {bottom} {n} {up}"
                        );
                        for r in (0..top).chain(bottom + 1..ROWS) {
                            assert_eq!(
                                after[usize::from(r)],
                                before[usize::from(r)],
                                "outside {r}"
                            );
                        }
                        for r in 0..ROWS {
                            assert_eq!(order.row_of(after[usize::from(r)]), Some(r), "inverse {r}");
                        }
                        assert!(order.is_consistent());

                        let len = bottom - top + 1;
                        for i in 0..len {
                            let expect_from = if up {
                                (i + n) % len
                            } else {
                                (i + len - n) % len
                            };
                            assert_eq!(
                                after[usize::from(top + i)],
                                before[usize::from(top + expect_from)],
                                "rotation {top} {bottom} {n} {up} at {i}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn out_of_range_and_oversized_rotations_change_nothing() {
        let mut order = Order::identity(4);
        order.rotate(2, 9, 1, true);
        order.rotate(3, 1, 1, true);
        order.rotate(0, 3, 9, true);
        order.rotate(0, 3, 0, false);
        assert_eq!(
            (0..4)
                .map(|r| order.slot_of(r).unwrap())
                .collect::<Vec<_>>(),
            vec![0, 1, 2, 3]
        );
        assert_eq!(order.slot_of(4), None);
        assert_eq!(order.row_of(4), None);
    }

    #[test]
    fn a_broken_table_is_reported() {
        let mut order = Order::identity(3);
        order.rows[0] = 1;
        assert!(!order.is_consistent());
    }
}
