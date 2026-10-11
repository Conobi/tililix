//! What a pane's status badge shows, and where: at the end of its header
//! when it has one, else in its corner indicator.

use super::{AttentionKind, PaneStatus, ProgressState};
use crate::PaneId;

/// The progress glyph of a badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressGlyph {
    /// A pie filled to this percentage.
    Pie(u8),
    /// Indeterminate progress: a pulsing pie.
    Pulsing,
    Failed,
    Paused,
}

/// A badge's progress part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressBadge {
    pub glyph: ProgressGlyph,
    /// `"40%"` (no locale formatting), `"Failed"`, or nothing.
    pub text: Option<String>,
}

/// Everything one pane's badge shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PaneBadge {
    pub progress: Option<ProgressBadge>,
    pub attention: Option<AttentionKind>,
    /// Custom shaders run in the pane; set for the pane focused in its window only.
    pub shaders: bool,
}

impl PaneBadge {
    /// Nothing to show: the badge hides.
    pub fn is_empty(&self) -> bool {
        self.progress.is_none() && self.attention.is_none() && !self.shaders
    }
}

/// Maps `status` to its badge. `shaders_running`: the pane has the focus in its window and at
/// least one custom shader runs there.
pub fn pane_badge(status: &PaneStatus, shaders_running: bool) -> PaneBadge {
    let pct = |p: u8| format!("{}%", p.min(100));
    let progress = status.progress.and_then(|state| {
        let (glyph, text) = match state {
            ProgressState::Remove => return None,
            ProgressState::Set(p) => (ProgressGlyph::Pie(p.min(100)), Some(pct(p))),
            ProgressState::Indeterminate => (ProgressGlyph::Pulsing, None),
            ProgressState::Error(_) => (ProgressGlyph::Failed, Some("Failed".to_owned())),
            ProgressState::Paused(p) => (ProgressGlyph::Paused, p.map(pct)),
        };
        Some(ProgressBadge { glyph, text })
    });
    PaneBadge {
        progress,
        attention: status.highlight,
        shaders: shaders_running,
    }
}

/// A header exists when the tab has more than one pane and none is
/// maximised, or `pane` is the maximised one (it keeps its header). A lone
/// pane, or one hidden behind a maximised sibling, has none.
pub fn header_exists(pane_count: usize, maximized: Option<PaneId>, pane: PaneId) -> bool {
    match maximized {
        Some(shown) => shown == pane,
        None => pane_count > 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn status(progress: Option<ProgressState>) -> PaneStatus {
        PaneStatus {
            highlight: None,
            progress,
        }
    }

    #[test]
    fn each_progress_state_has_its_badge() {
        let pct = |p: &str| Some(p.to_owned());
        let cases = [
            (ProgressState::Set(40), ProgressGlyph::Pie(40), pct("40%")),
            (ProgressState::Set(0), ProgressGlyph::Pie(0), pct("0%")),
            (
                ProgressState::Set(100),
                ProgressGlyph::Pie(100),
                pct("100%"),
            ),
            (ProgressState::Indeterminate, ProgressGlyph::Pulsing, None),
            (
                ProgressState::Error(None),
                ProgressGlyph::Failed,
                pct("Failed"),
            ),
            (
                ProgressState::Error(Some(30)),
                ProgressGlyph::Failed,
                pct("Failed"),
            ),
            (
                ProgressState::Paused(Some(30)),
                ProgressGlyph::Paused,
                pct("30%"),
            ),
            (ProgressState::Paused(None), ProgressGlyph::Paused, None),
        ];
        for (state, glyph, text) in cases {
            assert_eq!(
                pane_badge(&status(Some(state)), false).progress,
                Some(ProgressBadge { glyph, text }),
                "{state:?}"
            );
        }
        assert_eq!(
            pane_badge(&status(Some(ProgressState::Remove)), false),
            PaneBadge::default()
        );
    }

    #[test]
    fn attention_and_progress_show_together() {
        let badge = pane_badge(
            &PaneStatus {
                highlight: Some(AttentionKind::Bell),
                progress: Some(ProgressState::Set(5)),
            },
            false,
        );
        assert_eq!(badge.attention, Some(AttentionKind::Bell));
        assert!(badge.progress.is_some());
        assert!(!badge.is_empty());
        assert!(pane_badge(&PaneStatus::default(), false).is_empty());
    }

    #[test]
    fn a_header_exists_for_split_unmaximised_panes_and_the_maximised_one() {
        let (a, b) = (PaneId(Uuid::from_u128(1)), PaneId(Uuid::from_u128(2)));
        assert!(!header_exists(1, None, a), "a lone pane");
        assert!(!header_exists(0, None, a));
        assert!(header_exists(2, None, a));
        assert!(
            header_exists(2, Some(a), a),
            "the maximised pane keeps its header"
        );
        assert!(
            !header_exists(2, Some(a), b),
            "a pane hidden behind it has none"
        );
    }

    #[test]
    fn the_shader_mark_alone_keeps_the_badge_shown() {
        let badge = pane_badge(&PaneStatus::default(), true);
        assert!(badge.shaders);
        assert!(!badge.is_empty());
        assert!(!pane_badge(&PaneStatus::default(), false).shaders);
    }
}
