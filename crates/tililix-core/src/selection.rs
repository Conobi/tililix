//! The drag threshold of a mouse selection. Deterministic; no terminal. The word and line
//! rules live in the engine, next to the text they read.

/// Whether a char drag has started: the pointer moved `dx` across from the press by at least
/// half of `cell_width` (same unit), or entered another row (Ghostty's rule).
pub fn drag_started(dx: f64, other_row: bool, cell_width: f64) -> bool {
    other_row || 2.0 * dx.abs() >= cell_width
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn half_a_cell_starts_a_drag() {
        assert!(!drag_started(4.9, false, 10.0));
        assert!(drag_started(-5.0, false, 10.0));
        assert!(drag_started(0.0, true, 10.0));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn the_drag_threshold_is_monotonic(
            d in 0.0f64..50.0,
            more in 0.0f64..50.0,
            width in 1.0f64..40.0,
            other_row in any::<bool>(),
        ) {
            if drag_started(d, other_row, width) {
                prop_assert!(drag_started(d + more, other_row, width));
                prop_assert!(drag_started(-(d + more), other_row, width));
            }
            prop_assert!(drag_started(d, true, width));
        }
    }
}
