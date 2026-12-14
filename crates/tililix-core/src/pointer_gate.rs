//! Tells a pointer that really moved from a motion event GTK sends because
//! the widgets under a resting pointer changed.
//!
//! Positions are in window-surface coordinates: they do not change when a
//! split, a close or a resize moves pane edges under a still pointer, unlike
//! the pane-local coordinates a motion controller reports.

/// Largest per-axis difference, in pixels, still counted as the same
/// position (fractional rounding between synthetic and real events).
const EPSILON: f64 = 0.5;

/// Remembers the last pointer position and judges whether a new one is
/// movement. One per tab, so crossing from one pane into another counts.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct PointerGate {
    last: Option<(f64, f64)>,
}

impl PointerGate {
    /// A gate that has seen nothing: its first position is only recorded.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records `pos` and returns whether the pointer moved since the last
    /// one. The first position after [`Self::new`] or [`Self::reset`] only
    /// records: that event is how a pointer already resting there gets
    /// reported, not movement.
    pub fn moved_to(&mut self, pos: (f64, f64)) -> bool {
        let moved = self
            .last
            .is_some_and(|(x, y)| (x - pos.0).abs() > EPSILON || (y - pos.1).abs() > EPSILON);
        self.last = Some(pos);
        moved
    }

    /// Forgets the last position, for when the window stops being active or
    /// is hidden: the pointer may be anywhere when it comes back.
    pub fn reset(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_position_only_records() {
        let mut gate = PointerGate::new();
        assert!(!gate.moved_to((10.0, 20.0)));
    }

    #[test]
    fn the_same_position_is_not_movement() {
        let mut gate = PointerGate::new();
        gate.moved_to((10.0, 20.0));
        assert!(!gate.moved_to((10.0, 20.0)));
        assert!(!gate.moved_to((10.3, 19.8)), "within the epsilon");
    }

    #[test]
    fn a_different_position_is_movement() {
        let mut gate = PointerGate::new();
        gate.moved_to((10.0, 20.0));
        assert!(gate.moved_to((11.0, 20.0)));
        assert!(gate.moved_to((11.0, 25.0)));
    }

    #[test]
    fn reset_makes_the_next_position_a_record_again() {
        let mut gate = PointerGate::new();
        gate.moved_to((10.0, 20.0));
        gate.reset();
        assert!(!gate.moved_to((300.0, 400.0)));
        assert!(gate.moved_to((301.0, 400.0)));
    }

    #[test]
    fn a_still_pointer_stays_still_after_a_move() {
        let mut gate = PointerGate::new();
        gate.moved_to((0.0, 0.0));
        assert!(gate.moved_to((5.0, 5.0)));
        assert!(!gate.moved_to((5.0, 5.0)));
    }
}
