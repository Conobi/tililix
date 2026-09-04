//! Core type definitions shared across Tililix crates.

use serde::{Deserialize, Serialize};

/// Unique identifier for a terminal pane (re-exported so every existing
/// `tililix_core::PaneId` path resolves unchanged).
pub use crate::ids::PaneId;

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
/// Three outcomes, chosen from how many panes the source session holds and
/// whether the drop landed on the pane's own window:
/// - a session with **≥2 panes** → tear the pane off into a session of its own
///   (`NewSession`);
/// - a **sole pane** dropped on **another** window → move the whole session
///   there intact (`MoveSession`), since a lone pane *is* its session and cannot
///   be torn off without emptying the source;
/// - a **sole pane** dropped on **its own** window (or a degenerate zero count)
///   → `Inert`: detaching and rebuilding it in place changes nothing the user
///   can see except the session's ordinal and therefore its tab colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneDropOutcome {
    /// Detach the pane and give it a session of its own.
    NewSession,
    /// Move the pane's whole (single-pane) session to the drop window.
    MoveSession,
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
    /// registry and model disagree — and is refused rather than acted on. A sole
    /// pane cannot be torn off (that would empty its session), so it is `Inert`
    /// on its own window and a whole-session `MoveSession` across windows.
    pub fn resolve(same_window: bool, source_pane_count: usize) -> Self {
        if source_pane_count == 0 {
            return Self::Inert;
        }
        if source_pane_count == 1 {
            return if same_window {
                Self::Inert
            } else {
                Self::MoveSession
            };
        }
        Self::NewSession
    }
}

/// Which of the two mutually-exclusive centre widgets a window's header shows.
///
/// A window with multiple sessions (or a tab transfer in progress) shows the
/// tab bar; a lone-session window shows a draggable title.  The two are never
/// visible at the same time — exactly one expands to fill the header's centre.
///
/// The GTK layer derives this from `AdwTabBar::is_tabs_revealed()` via
/// [`HeaderMode::from_tabs_revealed`], keeping the decision pure and testable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderMode {
    /// Tab bar visible and expanding; title widget hidden.
    TabBar,
    /// Title widget visible and expanding; tab bar collapsed.
    Title,
}

impl HeaderMode {
    /// Derives the header mode from the tab bar's actual reveal state.
    pub fn from_tabs_revealed(tabs_revealed: bool) -> Self {
        if tabs_revealed {
            Self::TabBar
        } else {
            Self::Title
        }
    }

    /// Whether the tab bar should expand to fill the header centre.
    pub fn tab_bar_expands(self) -> bool {
        self == Self::TabBar
    }

    /// Whether the title widget should be visible.
    pub fn title_visible(self) -> bool {
        self == Self::Title
    }
}

/// A pane's rectangle in drop-surface coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneRect {
    /// The pane this rectangle belongs to.
    pub id: PaneId,
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width in pixels.
    pub width: f64,
    /// Height in pixels.
    pub height: f64,
}

/// Finds the pane under a point, and which of its quadrants the point is in.
///
/// A tiling layout's panes never overlap, so the first containing rectangle
/// wins. The top and left edges belong to a rectangle and the bottom and right
/// edges do not, so two adjacent panes never both claim a shared boundary.
/// Zero-area rectangles — an unallocated or hidden pane — are skipped, and a
/// non-finite coordinate matches nothing.
///
/// Returns `None` when the point lies outside every pane.
pub fn hit_test_panes(rects: &[PaneRect], x: f64, y: f64) -> Option<(PaneId, DragQuadrant)> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }

    for r in rects {
        if r.width <= 0.0 || r.height <= 0.0 {
            continue;
        }
        if x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height {
            let quadrant = DragQuadrant::from_position(x - r.x, y - r.y, r.width, r.height);
            return Some((r.id, quadrant));
        }
    }
    None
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
    fn pane_drop_other_window_lone_pane_moves_the_session() {
        assert_eq!(
            PaneDropOutcome::resolve(false, 1),
            PaneDropOutcome::MoveSession,
            "a sole pane cannot be torn off; across windows it moves its whole session"
        );
    }

    #[test]
    fn pane_drop_other_window_multi_pane_creates_session() {
        assert_eq!(
            PaneDropOutcome::resolve(false, 2),
            PaneDropOutcome::NewSession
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

    fn rect(id: PaneId, x: f64, y: f64, w: f64, h: f64) -> PaneRect {
        PaneRect {
            id,
            x,
            y,
            width: w,
            height: h,
        }
    }

    #[test]
    fn hit_test_finds_the_pane_and_quadrant() {
        let left = PaneId(uuid::Uuid::new_v4());
        let right = PaneId(uuid::Uuid::new_v4());
        let rects = vec![
            rect(left, 0.0, 0.0, 100.0, 100.0),
            rect(right, 100.0, 0.0, 100.0, 100.0),
        ];

        assert_eq!(
            hit_test_panes(&rects, 10.0, 50.0),
            Some((left, DragQuadrant::Left))
        );
        assert_eq!(
            hit_test_panes(&rects, 190.0, 50.0),
            Some((right, DragQuadrant::Right)),
            "the quadrant is relative to the pane, not the surface"
        );
        assert_eq!(
            hit_test_panes(&rects, 150.0, 5.0),
            Some((right, DragQuadrant::Top))
        );
    }

    #[test]
    fn hit_test_misses_outside_every_rect() {
        let a = PaneId(uuid::Uuid::new_v4());
        let rects = vec![rect(a, 10.0, 10.0, 50.0, 50.0)];

        assert_eq!(hit_test_panes(&rects, 5.0, 30.0), None);
        assert_eq!(hit_test_panes(&rects, 30.0, 5.0), None);
        assert_eq!(
            hit_test_panes(&rects, 60.0, 30.0),
            None,
            "right edge is exclusive"
        );
        assert_eq!(
            hit_test_panes(&rects, 30.0, 60.0),
            None,
            "bottom edge is exclusive"
        );
        assert_eq!(hit_test_panes(&[], 30.0, 30.0), None);
    }

    #[test]
    fn hit_test_includes_the_top_left_edge() {
        let a = PaneId(uuid::Uuid::new_v4());
        let rects = vec![rect(a, 10.0, 10.0, 50.0, 50.0)];
        assert_eq!(
            hit_test_panes(&rects, 10.0, 10.0),
            Some((a, DragQuadrant::Left)),
            "adjacent panes must not both claim a shared boundary"
        );
    }

    #[test]
    fn hit_test_skips_unallocated_rects() {
        let ghost = PaneId(uuid::Uuid::new_v4());
        let real = PaneId(uuid::Uuid::new_v4());
        let rects = vec![
            rect(ghost, 0.0, 0.0, 0.0, 0.0),
            rect(real, 0.0, 0.0, 100.0, 100.0),
        ];

        assert_eq!(
            hit_test_panes(&rects, 10.0, 50.0),
            Some((real, DragQuadrant::Left)),
            "a zero-area rect must never win"
        );
    }

    #[test]
    fn hit_test_ignores_non_finite_coordinates() {
        let a = PaneId(uuid::Uuid::new_v4());
        let rects = vec![rect(a, 0.0, 0.0, 100.0, 100.0)];
        assert_eq!(hit_test_panes(&rects, f64::NAN, 50.0), None);
        assert_eq!(hit_test_panes(&rects, 50.0, f64::INFINITY), None);
    }

    #[test]
    fn header_mode_mutual_exclusivity() {
        for revealed in [true, false] {
            let mode = HeaderMode::from_tabs_revealed(revealed);
            assert_ne!(
                mode.tab_bar_expands(),
                mode.title_visible(),
                "exactly one of tab_bar/title must be active (tabs_revealed={revealed})"
            );
        }
    }

    #[test]
    fn header_mode_revealed_shows_tab_bar() {
        let mode = HeaderMode::from_tabs_revealed(true);
        assert_eq!(mode, HeaderMode::TabBar);
        assert!(mode.tab_bar_expands());
        assert!(!mode.title_visible());
    }

    #[test]
    fn header_mode_hidden_shows_title() {
        let mode = HeaderMode::from_tabs_revealed(false);
        assert_eq!(mode, HeaderMode::Title);
        assert!(!mode.tab_bar_expands());
        assert!(mode.title_visible());
    }
}
