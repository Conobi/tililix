//! What a pane shows about itself (progress, attention, a bell just rung,
//! shaders, font zoom),
//! and where: at the end of its header when it has one, else in its corner.

use crate::notify::{AttentionKind, PaneStatus, ProgressState};
use crate::{FontZoom, PaneId};
use tililix_i18n::{gettext, gettext_f};

/// The glyph of a progress indicator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressGlyph {
    /// A pie filled to this percentage.
    Pie(u8),
    /// Indeterminate progress: a pulsing pie.
    Pulsing,
    Failed,
    Paused,
}

/// A progress indicator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressBadge {
    pub glyph: ProgressGlyph,
    /// `"40%"`, `"Failed"` (both in the session language), or nothing.
    pub text: Option<String>,
}

/// One item a pane shows at the end of its header, or in its corner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneIndicator {
    Progress(ProgressBadge),
    Attention(AttentionKind),
    /// The pane's visual bell just rang: a bell shown briefly.
    Rang,
    /// Custom shaders run in the pane.
    Shaders,
    /// The pane's font is zoomed; clicking the item resets it.
    ZoomReset(FontZoom),
}

/// What `status` and the pane's state show, in display order: progress,
/// attention, the bell just rung, shaders, then the zoom reset (the one
/// interactive item, next to the window buttons). Empty when there is
/// nothing to show.
///
/// `shaders_running`: the pane has the focus in its window and at least one
/// custom shader runs there. `rang`: its visual bell is flashing; no second
/// bell shows next to an unread bell's. The zoom reset shows only while
/// `zoom` is not the default.
pub fn pane_indicators(
    status: &PaneStatus,
    shaders_running: bool,
    rang: bool,
    zoom: FontZoom,
) -> Vec<PaneIndicator> {
    // Translators: [status] Pane header › Progress badge, zoom button and tab indicator tooltip; Preferences › opacity, tint and unfocused-text sliders. A percentage: the progress of a program, the font zoom level or the value of a slider. Use your language's percent typography (French: “40 %” with a no-break space). {percent}: a whole number, e.g. `40`.
    let pct = |p: u8| gettext_f("{percent}%", &[("percent", &p.min(100))]);
    let progress = status.progress.and_then(|state| {
        let (glyph, text) = match state {
            ProgressState::Remove => return None,
            ProgressState::Set(p) => (ProgressGlyph::Pie(p.min(100)), Some(pct(p))),
            ProgressState::Indeterminate => (ProgressGlyph::Pulsing, None),
            // Translators: [status] Pane header › Progress badge. The program reported that its task failed. Max 20 chars.
            ProgressState::Error(_) => (ProgressGlyph::Failed, Some(gettext("Failed"))),
            ProgressState::Paused(p) => (ProgressGlyph::Paused, p.map(pct)),
        };
        Some(PaneIndicator::Progress(ProgressBadge { glyph, text }))
    });
    progress
        .into_iter()
        .chain(status.highlight.map(PaneIndicator::Attention))
        .chain(
            (rang && status.highlight != Some(AttentionKind::Bell)).then_some(PaneIndicator::Rang),
        )
        .chain(shaders_running.then_some(PaneIndicator::Shaders))
        .chain((!zoom.is_default()).then_some(PaneIndicator::ZoomReset(zoom)))
        .collect()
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

    /// The progress item of `status`, if any.
    fn progress_of(status: &PaneStatus) -> Option<ProgressBadge> {
        pane_indicators(status, false, false, FontZoom::DEFAULT)
            .into_iter()
            .find_map(|item| match item {
                PaneIndicator::Progress(badge) => Some(badge),
                _ => None,
            })
    }

    #[test]
    fn each_progress_state_has_its_indicator() {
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
                progress_of(&status(Some(state))),
                Some(ProgressBadge { glyph, text }),
                "{state:?}"
            );
        }
        assert!(pane_indicators(
            &status(Some(ProgressState::Remove)),
            false,
            false,
            FontZoom::DEFAULT
        )
        .is_empty());
    }

    #[test]
    fn every_indicator_shows_together_in_display_order() {
        let zoom = FontZoom::DEFAULT.zoom_in();
        let items = pane_indicators(
            &PaneStatus {
                highlight: Some(AttentionKind::Notification),
                progress: Some(ProgressState::Set(5)),
            },
            true,
            true,
            zoom,
        );
        assert_eq!(
            items,
            [
                PaneIndicator::Progress(ProgressBadge {
                    glyph: ProgressGlyph::Pie(5),
                    text: Some("5%".to_owned()),
                }),
                PaneIndicator::Attention(AttentionKind::Notification),
                PaneIndicator::Rang,
                PaneIndicator::Shaders,
                PaneIndicator::ZoomReset(zoom),
            ]
        );
        assert!(
            pane_indicators(&PaneStatus::default(), false, false, FontZoom::DEFAULT).is_empty()
        );
    }

    #[test]
    fn a_ring_shows_a_bell_unless_an_unread_bell_already_does() {
        let idle = PaneStatus::default();
        assert_eq!(
            pane_indicators(&idle, false, true, FontZoom::DEFAULT),
            [PaneIndicator::Rang]
        );
        let unread = PaneStatus {
            highlight: Some(AttentionKind::Bell),
            ..PaneStatus::default()
        };
        assert_eq!(
            pane_indicators(&unread, false, true, FontZoom::DEFAULT),
            [PaneIndicator::Attention(AttentionKind::Bell)]
        );
    }

    #[test]
    fn shaders_or_a_zoom_alone_show_an_indicator() {
        let idle = PaneStatus::default();
        assert_eq!(
            pane_indicators(&idle, true, false, FontZoom::DEFAULT),
            [PaneIndicator::Shaders]
        );
        let small = FontZoom::DEFAULT.zoom_out();
        assert_eq!(
            pane_indicators(&idle, false, false, small),
            [PaneIndicator::ZoomReset(small)]
        );
        assert!(
            pane_indicators(&idle, false, false, small.reset()).is_empty(),
            "no reset item at 100%"
        );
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
}
