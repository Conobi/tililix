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
}
