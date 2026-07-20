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
