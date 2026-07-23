//! Core type definitions shared across Tililix crates.

use serde::{Deserialize, Serialize};

/// Unique identifier for a terminal pane.
pub type PaneId = uuid::Uuid;

/// Direction of a split in the pane tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitDirection {
    /// Side by side (left | right).
    Horizontal,
    /// Stacked (top / bottom).
    Vertical,
}

impl SplitDirection {
    /// Returns the opposite direction.
    pub fn opposite(self) -> Self {
        match self {
            Self::Horizontal => Self::Vertical,
            Self::Vertical => Self::Horizontal,
        }
    }
}

/// Direction for spatial pane navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Navigate upward.
    Up,
    /// Navigate downward.
    Down,
    /// Navigate left.
    Left,
    /// Navigate right.
    Right,
}

/// Quadrant within a widget, used for drag-and-drop placement.
///
/// Determined by which of four diagonal-divided triangles the cursor
/// falls into. Maps to a split direction and insertion order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragQuadrant {
    /// Source placed left of target (horizontal split, source first).
    Left,
    /// Source placed above target (vertical split, source first).
    Top,
    /// Source placed right of target (horizontal split, source second).
    Right,
    /// Source placed below target (vertical split, source second).
    Bottom,
}

impl DragQuadrant {
    /// Determines which quadrant a point falls into within a rectangle.
    ///
    /// Computes the signed pixel offset from the widget center on each
    /// axis. The axis with the larger absolute offset wins: positive-x
    /// means Right, negative-x means Left, positive-y means Bottom,
    /// negative-y means Top. This naturally adapts to non-square widgets
    /// without normalizing away the aspect ratio.
    pub fn from_position(x: f64, y: f64, width: f64, height: f64) -> Self {
        let dx = x - width / 2.0;
        let dy = y - height / 2.0;
        if dx.abs() >= dy.abs() {
            if dx >= 0.0 {
                Self::Right
            } else {
                Self::Left
            }
        } else if dy >= 0.0 {
            Self::Bottom
        } else {
            Self::Top
        }
    }

    /// Returns the split direction for this quadrant.
    pub fn split_direction(self) -> SplitDirection {
        match self {
            Self::Left | Self::Right => SplitDirection::Horizontal,
            Self::Top | Self::Bottom => SplitDirection::Vertical,
        }
    }

    /// Returns true if the dragged pane should be the first (start) child.
    pub fn is_first(self) -> bool {
        matches!(self, Self::Left | Self::Top)
    }
}

/// What dropping a pane onto a tab bar should do.
///
/// The only interesting case is the inert one: a session's sole pane dropped
/// on its own window's tab bar would be detached and immediately rebuilt as a
/// session in the same window, changing nothing the user can see except the
/// session's ordinal and therefore its tab colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneDropOutcome {
    /// Detach the pane and give it a session of its own.
    NewSession,
    /// Do nothing, but report the drop as handled so it does not read as a
    /// failed drag.
    Inert,
}

impl PaneDropOutcome {
    /// Decides the outcome from the two facts that matter.
    ///
    /// `same_window` is whether the pane's current window is the one whose tab
    /// bar received the drop. `source_pane_count` is how many panes the pane's
    /// session holds, including itself. A count of zero is degenerate — the
    /// registry and model disagree — and is refused rather than acted on.
    pub fn resolve(same_window: bool, source_pane_count: usize) -> Self {
        if source_pane_count == 0 {
            return Self::Inert;
        }
        if same_window && source_pane_count <= 1 {
            Self::Inert
        } else {
            Self::NewSession
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quadrant_top() {
        assert_eq!(
            DragQuadrant::from_position(50.0, 10.0, 100.0, 100.0),
            DragQuadrant::Top
        );
    }

    #[test]
    fn quadrant_bottom() {
        assert_eq!(
            DragQuadrant::from_position(50.0, 90.0, 100.0, 100.0),
            DragQuadrant::Bottom
        );
    }

    #[test]
    fn quadrant_left() {
        assert_eq!(
            DragQuadrant::from_position(10.0, 50.0, 100.0, 100.0),
            DragQuadrant::Left
        );
    }

    #[test]
    fn quadrant_right() {
        assert_eq!(
            DragQuadrant::from_position(90.0, 50.0, 100.0, 100.0),
            DragQuadrant::Right
        );
    }

    #[test]
    fn quadrant_nonsquare_widget() {
        assert_eq!(
            DragQuadrant::from_position(150.0, 10.0, 200.0, 50.0),
            DragQuadrant::Right
        );
        assert_eq!(
            DragQuadrant::from_position(100.0, 40.0, 200.0, 50.0),
            DragQuadrant::Bottom
        );
    }

    #[test]
    fn quadrant_exact_center_defaults() {
        let q = DragQuadrant::from_position(50.0, 50.0, 100.0, 100.0);
        assert!(matches!(
            q,
            DragQuadrant::Top | DragQuadrant::Bottom | DragQuadrant::Left | DragQuadrant::Right
        ));
    }

    #[test]
    fn quadrant_corners() {
        let q = DragQuadrant::from_position(0.0, 0.0, 100.0, 100.0);
        assert!(matches!(q, DragQuadrant::Top | DragQuadrant::Left));
    }

    #[test]
    fn quadrant_split_direction_mapping() {
        assert_eq!(
            DragQuadrant::Left.split_direction(),
            SplitDirection::Horizontal
        );
        assert_eq!(
            DragQuadrant::Right.split_direction(),
            SplitDirection::Horizontal
        );
        assert_eq!(
            DragQuadrant::Top.split_direction(),
            SplitDirection::Vertical
        );
        assert_eq!(
            DragQuadrant::Bottom.split_direction(),
            SplitDirection::Vertical
        );
    }

    #[test]
    fn quadrant_is_first() {
        assert!(DragQuadrant::Left.is_first());
        assert!(DragQuadrant::Top.is_first());
        assert!(!DragQuadrant::Right.is_first());
        assert!(!DragQuadrant::Bottom.is_first());
    }

    #[test]
    fn pane_drop_same_window_lone_pane_is_inert() {
        assert_eq!(
            PaneDropOutcome::resolve(true, 1),
            PaneDropOutcome::Inert,
            "rebuilding a session's only pane in its own window changes nothing"
        );
    }

    #[test]
    fn pane_drop_same_window_multi_pane_creates_session() {
        assert_eq!(
            PaneDropOutcome::resolve(true, 2),
            PaneDropOutcome::NewSession
        );
        assert_eq!(
            PaneDropOutcome::resolve(true, 5),
            PaneDropOutcome::NewSession
        );
    }

    #[test]
    fn pane_drop_other_window_always_creates_session() {
        assert_eq!(
            PaneDropOutcome::resolve(false, 1),
            PaneDropOutcome::NewSession,
            "the lone-pane guard is lifted across windows: this is a real move"
        );
        assert_eq!(
            PaneDropOutcome::resolve(false, 4),
            PaneDropOutcome::NewSession
        );
    }

    #[test]
    fn pane_drop_zero_count_is_inert_not_a_panic() {
        assert_eq!(
            PaneDropOutcome::resolve(true, 0),
            PaneDropOutcome::Inert,
            "a session reporting no panes is degenerate; refuse rather than act"
        );
        assert_eq!(PaneDropOutcome::resolve(false, 0), PaneDropOutcome::Inert);
    }
}
